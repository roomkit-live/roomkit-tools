//! Run one test executable, keeping its exit status independent of log presentation.
use roomkit::model::Metadata;
use roomkit_ai::{AiTool, Tool, ToolError, ToolFuture, ToolResult, current_tool_call};
use roomkit_tools_process::{CapturedOutput, ShellInput, ShellTool};
use serde::Deserialize;
use serde_json::json;
use std::{fmt::Write, num::NonZeroU64, time::Instant};
use tokio_util::sync::CancellationToken;

const RUN_TESTS: &str = "run_tests";

/// Run one test executable under the shell configuration supplied by the host.
#[derive(Clone, Debug)]
pub struct RunTests(ShellTool);

impl RunTests {
    /// Use the configured workspace, environment, archives and process limits.
    pub fn new(tool: ShellTool) -> Self {
        Self(tool)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    program: String,
    #[serde(default)]
    args: Vec<String>,
    cwd: Option<String>,
    timeout_ms: Option<NonZeroU64>,
}

impl Input {
    fn command(self) -> Result<ShellInput, ToolError> {
        if self.program.is_empty() || self.program.starts_with('-') {
            return Err(ToolError::refused(
                "Expected a test executable name or path",
            ));
        }
        // The supervisor launches /bin/sh. exec replaces that shell with the
        // runner; every argument is a single literal word, including empty ones.
        let mut command = String::from("exec");
        for word in std::iter::once(self.program).chain(self.args) {
            command.push_str(" '");
            command.push_str(&word.replace('\'', "'\\''"));
            command.push('\'');
        }
        Ok(ShellInput {
            cwd: self.cwd,
            timeout_ms: self.timeout_ms,
            ..ShellInput::new(command)
        })
    }
}

impl Tool for RunTests {
    fn definition(&self) -> AiTool {
        AiTool {
            name: RUN_TESTS.into(),
            description: "Run a test executable with literal arguments. Returns its verdict, exit status, duration and the last 15 lines of each stream. Pass the runner directly, e.g. program=npx, args=[vitest,run].".into(),
            parameters: json!({"type":"object", "additionalProperties":false,
                "required":["program"], "properties":{
                    "program":{"type":"string","minLength":1},
                    "args":{"type":"array","items":{"type":"string"}},
                    "cwd":{"type":"string","description":"Workspace-relative working directory."},
                    "timeout_ms":{"type":"integer","minimum":1}
            }}),
            changes_state: false,
            tags: Vec::new(),
            defer_loading: false,
        }
    }

    fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
        let shell = self.0.clone();
        Box::pin(async move {
            if name != RUN_TESTS {
                return Err(ToolError::unserved(name));
            }
            let input: Input = serde_json::from_value(arguments.into())
                .map_err(|e| ToolError::refused(e.to_string()))?;
            let command = input.command()?;
            let call =
                current_tool_call().ok_or_else(|| ToolError::refused("Missing test caller"))?;
            let (Some(room), Some(agent)) = (call.room_id, call.channel_id) else {
                return Err(ToolError::refused("Missing test room or agent"));
            };
            let owner = crate::roomkit_owner(room.as_str(), agent.as_str());
            let cancel = CancellationToken::new();
            let _cancel_on_drop = cancel.clone().drop_guard();
            let start = Instant::now();
            let result = shell
                .shell_owned(&owner, command, &cancel)
                .await
                .map_err(|e| ToolError::failed(e.to_string()))?
                .data;
            let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
            let verdict = if result.process_id.is_some() {
                "running"
            } else if result.timed_out {
                "timed_out"
            } else if result.exit_code == Some(0) {
                "passed"
            } else {
                "failed"
            };
            let mut data = json!(result);
            data["verdict"] = verdict.into();
            data["duration_ms"] = elapsed.into();
            let mut text = format!(
                "verdict={verdict} exit_code={} duration_ms={elapsed}",
                data["exit_code"]
            );
            if let Some(signal) = result.signal {
                let _ = write!(text, " signal={signal}");
            }
            if let Some(id) = &result.process_id {
                let _ = write!(text, " process_id={id}");
            }
            if !result.output_complete {
                text.push_str(" output_complete=false");
            }
            // Put both recovery handles before either stream of test output.
            for (label, stream) in [("stdout", &result.stdout), ("stderr", &result.stderr)] {
                if let Some(id) = stream.archive.as_ref().and_then(|a| a.archive_id.as_ref()) {
                    let _ = write!(text, "\n{label}.archive_id={id}");
                }
            }
            append_tail(&mut text, "stdout", &result.stdout);
            append_tail(&mut text, "stderr", &result.stderr);
            call.structured_content
                .replace(Some(Metadata::from_iter([("data".into(), data)]).into()));
            Ok(ToolResult::Text(text))
        })
    }
}

fn append_tail(text: &mut String, label: &str, stream: &CapturedOutput) {
    let from = stream
        .text
        .match_indices('\n')
        .rev()
        .skip(usize::from(stream.text.ends_with('\n')))
        .nth(14)
        .map_or(0, |(i, _)| i + 1);
    if !stream.text.is_empty() {
        let omitted = if stream.truncated || from > 0 {
            " (tail)"
        } else {
            ""
        };
        let _ = write!(text, "\n{label}{omitted}:\n{}", &stream.text[from..]);
    }
}
