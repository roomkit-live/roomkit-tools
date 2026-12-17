//! Opt-in event waiting for the `process_status` adapter.
use super::ProcessStatus;
use crate::bridge::{current_owner, serve, tool_error};
use roomkit::model::Metadata;
use roomkit_ai::{AiTool, Tool, ToolError, ToolFuture};
use roomkit_tools_core::Output;
use roomkit_tools_process::{
    ProcessSession, ProcessState, ProcessStatusInput, ProcessStatusResult,
};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

impl ProcessStatus {
    /// Offer an optional wait for completion on the existing owner-scoped tool.
    /// Choose a maximum below the channel's per-call timeout. A pending turn
    /// directive wakes the tool so the agent can act on it between rounds.
    #[must_use]
    pub fn with_exit_wait(self, maximum: Duration) -> impl Tool + Clone {
        Waiting {
            status: self,
            maximum,
        }
    }
}

#[derive(Clone)]
struct Waiting {
    status: ProcessStatus,
    maximum: Duration,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    process_id: Option<String>,
    #[serde(default)]
    wait_for_exit: bool,
}

impl Tool for Waiting {
    fn definition(&self) -> AiTool {
        let mut tool = self.status.definition();
        tool.parameters["properties"]["wait_for_exit"] = json!({
            "type":"boolean",
            "description":format!("Default false. When only a job is pending, set true to wait for its exit, new instructions or up to {} ms. Omit process_id to wait for any currently running job. Returns the latest status. Waiting never stops the job.", self.maximum.as_millis())
        });
        tool
    }

    fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
        let session = self.status.session.clone();
        let maximum = self.maximum;
        serve(
            "process_status",
            name,
            arguments,
            || current_owner("process"),
            move |owner, input: Input, cancel| async move {
                let query = ProcessStatusInput {
                    process_id: input.process_id,
                };
                if !input.wait_for_exit {
                    return session
                        .status(Some(&owner), query, &cancel)
                        .await
                        .map_err(|e| tool_error(&e));
                }
                wait(&session, &owner, query, maximum, &cancel).await
            },
        )
    }
}

async fn wait(
    session: &ProcessSession,
    owner: &str,
    query: ProcessStatusInput,
    maximum: Duration,
    cancel: &CancellationToken,
) -> Result<Output<ProcessStatusResult>, ToolError> {
    // Subscribe first so even a job finishing during the first lookup is seen.
    let mut changes = session.subscribe();
    let snapshot = || async {
        session
            .status(Some(owner), query.clone(), cancel)
            .await
            .map_err(|e| tool_error(&e))
    };
    let first = snapshot().await?;
    let running: Vec<_> = first
        .data
        .processes
        .iter()
        .filter(|p| p.state == ProcessState::Running)
        .map(|p| p.process_id.as_str())
        .collect();
    if running.is_empty() {
        return Ok(first);
    }
    let deadline = tokio::time::sleep(maximum);
    tokio::pin!(deadline);
    loop {
        let wake = tokio::select! {
            ()=cancel.cancelled()=>return Err(ToolError::failed("Process wait cancelled")),
            ()=roomkit_ai::wait_for_steering()=>Some("Wait ended because the turn received a new instruction."),
            ()=&mut deadline=>Some("Wait limit reached. Running jobs continue."),
            change=changes.changed()=>change.err().map(|_|"Process session closed."),
        };
        let mut now = snapshot().await?;
        // Only the initial set of owned running jobs matters. Finished history,
        // jobs started later, output and other owners cannot resolve this wait.
        if running.iter().any(|id| {
            !now.data
                .processes
                .iter()
                .any(|p| p.process_id == *id && p.state == ProcessState::Running)
        }) {
            return Ok(now);
        }
        if let Some(reason) = wake {
            now.text.push_str(reason);
            return Ok(now);
        }
    }
}
