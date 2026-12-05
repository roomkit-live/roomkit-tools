//! Expose an executor directory supplied by the host.
use crate::LIST_EXECUTORS;
use roomkit::model::Metadata;
use roomkit_ai::{AiTool, Tool, ToolError, ToolFuture, ToolResult};
use std::future::Future;

pub trait ExecutorDirectory: Clone + Send + Sync + 'static {
    fn lines(&self) -> impl Future<Output = Result<Vec<String>, String>> + Send;
}

pub struct ListExecutors<H>(pub H);

impl<H: ExecutorDirectory> Tool for ListExecutors<H> {
    fn definition(&self) -> AiTool {
        AiTool {
            name: LIST_EXECUTORS.into(),
            description: "List the worker machines registered in this beta executor pool, including \
                their working directory, Git checkout when reported, RoomKit Code version, online status, execution and host OS, exposed profile IDs, models, tools, resources, labels \
                and free slots. Use this to answer questions about available executors."
                .into(),
            parameters: serde_json::json!({ "type": "object", "properties": {}, "additionalProperties": false }),
            tags: Vec::new(),
            changes_state: false,
            defer_loading: false,
        }
    }

    fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
        let inventory = self.0.clone();
        Box::pin(async move {
            if name != LIST_EXECUTORS {
                return Err(ToolError::unserved(name));
            }
            if !arguments.is_empty() {
                return Err(ToolError::refused("list_executors takes no arguments"));
            }
            Ok(ToolResult::Text(
                inventory
                    .lines()
                    .await
                    .map_err(ToolError::failed)?
                    .join("\n"),
            ))
        })
    }
}
