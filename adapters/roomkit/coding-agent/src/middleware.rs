//! Apply host file observations and scoped instructions around approved tool calls.
use roomkit::model::Metadata;
use roomkit_ai::{AiTool, Tool, ToolFuture, ToolResult, current_tool_call};
use serde_json::Value;
use std::{future::Future, sync::Arc};

pub trait WorkspaceInstructions: Send + Sync + 'static {
    fn in_workspace(&self, target: &str) -> String;
    fn rules(
        &self,
        room: &str,
        agent: &str,
        targets: Vec<String>,
    ) -> impl Future<Output = Option<String>> + Send;
}
struct Scoped<H> {
    inner: Arc<dyn Tool>,
    name: String,
    instructions: Arc<H>,
}
pub fn with_instructions<H: WorkspaceInstructions>(
    inner: Arc<dyn Tool>,
    instructions: Arc<H>,
) -> Arc<dyn Tool> {
    Arc::new(Scoped {
        name: inner.definition().name,
        inner,
        instructions,
    })
}
/// The paths a call of `name` with `arguments` reads, whose scoped rules
/// accompany its result.
fn targets(name: &str, arguments: &Metadata) -> Vec<String> {
    match name {
        "read" | "code_outline" | "list" | "grep" | "glob" => vec![
            arguments
                .get("path")
                .and_then(|p| p.as_str())
                .unwrap_or(".")
                .into(),
        ],
        "diff" => ["old_path", "new_path"]
            .iter()
            .filter_map(|key| {
                arguments
                    .get(*key)
                    .and_then(|p| p.as_str())
                    .map(str::to_owned)
            })
            .collect(),
        "patch" if arguments.get("dry_run").is_none_or(|value| value == true) => arguments
            .get("changes")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .flat_map(|change| {
                ["path", "from", "to"].into_iter().filter_map(move |key| {
                    change.get(key).and_then(|v| v.as_str()).map(str::to_owned)
                })
            })
            .collect(),
        _ => vec![],
    }
}

impl<H: WorkspaceInstructions> Tool for Scoped<H> {
    fn definition(&self) -> AiTool {
        self.inner.definition()
    }

    fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
        let caller = current_tool_call()
            .and_then(|call| Some((call.room_id?.to_string(), call.channel_id?.to_string())));
        let Some((room, agent)) = caller.filter(|_| name == self.name) else {
            return self.inner.handler(name, arguments);
        };
        let targets: Vec<String> = targets(&name, &arguments)
            .iter()
            .map(|target| self.instructions.in_workspace(target))
            .collect();
        let call = self.inner.handler(name, arguments);
        let instructions = self.instructions.clone();
        Box::pin(async move {
            let result = call.await?;
            if targets.is_empty() {
                return Ok(result);
            }
            let Some(rules) = instructions.rules(&room, &agent, targets).await else {
                return Ok(result);
            };
            Ok(ruled(result, rules))
        })
    }
}

/// `result`, the text the model reads of an exploration, with the nested
/// `rules` that apply there. The rules are a field of their own, that a
/// file's content cannot imitate as it could lines after its text, and lead:
/// the preview of an evicted result keeps the start of its one line.
fn ruled(result: ToolResult, rules: String) -> ToolResult {
    match result {
        ToolResult::Text(text) => {
            ToolResult::Json(serde_json::json!({ "project_instructions": rules, "text": text }))
        }
        other => other,
    }
}
pub trait FileObserver: Send + Sync + 'static {
    type Pending: Send;
    fn begin(self: Arc<Self>, room: String) -> impl Future<Output = Self::Pending> + Send;
    fn finish(&self, pending: Self::Pending) -> impl Future<Output = ()> + Send;
    fn observed(&self, room: &str, name: &str, data: &Value) -> impl Future<Output = ()> + Send;
}
struct Tracked<H> {
    inner: Arc<dyn Tool>,
    name: String,
    files: Arc<H>,
}
pub fn with_file_observer<H: FileObserver>(inner: Arc<dyn Tool>, files: Arc<H>) -> Arc<dyn Tool> {
    Arc::new(Tracked {
        name: inner.definition().name,
        inner,
        files,
    })
}
impl<H: FileObserver> Tool for Tracked<H> {
    fn definition(&self) -> AiTool {
        self.inner.definition()
    }

    fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
        let call = current_tool_call().filter(|_| name == self.name);
        let Some((room, copy)) =
            call.and_then(|call| Some((call.room_id?.to_string(), call.structured_content)))
        else {
            return self.inner.handler(name, arguments);
        };
        let files = self.files.clone();
        if matches!(name.as_str(), "shell" | crate::RUN_TESTS) {
            let call = self.inner.handler(name, arguments);
            return Box::pin(async move {
                // A failed command may still have changed files: compare either way.
                let pending = files.clone().begin(room).await;
                let result = call.await;
                files.finish(pending).await;
                result
            });
        }
        let call = self.inner.handler(name.clone(), arguments);
        Box::pin(async move {
            let result = call.await;
            // A served tool answers the text the model reads and leaves its
            // data as the call's structured copy.
            let data = copy.get().and_then(|copy| copy.get("data"));
            if let (Ok(_), Some(data)) = (&result, data) {
                files.observed(&room, &name, &data).await;
            }
            result
        })
    }
}
