//! Realtime voice consultation with the coding agent selected by the host.
use roomkit_ai::{ToolError, ToolHandler, ToolResult};
use std::future::Future;
pub const CONSULT: &str = "consult_coding_agent";
pub fn definition() -> serde_json::Value {
    serde_json::json!({
        "name":CONSULT,
        "description":"Ask the selected coding agent to handle the user's current spoken project question or development request. It receives the conversation and returns the result.",
        "parameters":{"type":"object","properties":{}}
    })
}
pub fn handler<F, Fut>(answer: F) -> ToolHandler
where
    F: Fn(Option<String>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<ToolResult, ToolError>> + Send + 'static,
{
    ToolHandler::new(move |name, _| {
        let id = roomkit_ai::current_tool_call()
            .filter(|_| name == CONSULT)
            .map(|call| call.tool_call_id);
        answer(id)
    })
}
