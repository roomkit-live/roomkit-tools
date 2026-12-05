//! Bridge the selected tools of a connected MCP server and keep its lease throughout a call.
use roomkit_ai::{AiTool, ToolError, ToolFuture, ToolHandler};
use std::collections::BTreeSet;

pub fn named(server: &str, tool: AiTool) -> AiTool {
    AiTool {
        name: alias(server, &tool.name),
        ..tool
    }
}
/// The name the model calls the tool `tool` of the server `id` by.
fn alias(id: &str, tool: &str) -> String {
    format!("mcp__{id}__{tool}")
}

/// `handler`, serving only the calls of `served`: another server's alias,
/// a tool of this server the agent did not select, or a bare name a
/// built-in tool also bears, goes to the next handler.
pub fn selected_handler(
    served: BTreeSet<String>,
    handler: ToolHandler,
    consumer: tokio::sync::watch::Receiver<()>,
) -> ToolHandler {
    ToolHandler::new(move |name, arguments| -> ToolFuture {
        if served.contains(&name) {
            let active = consumer.clone();
            let call = handler.call(name, arguments);
            return Box::pin(async move {
                let _active = active;
                call.await
            });
        }
        Box::pin(async move {
            Err(ToolError::unserved(format!(
                "MCP tool {name:?} is not selected"
            )))
        })
    })
}
