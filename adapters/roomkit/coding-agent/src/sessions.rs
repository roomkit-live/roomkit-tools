//! Agent-facing session discovery, correspondence and replies sent via the turn host.
use crate::{LIST_SESSIONS, SEND_MESSAGE};
use roomkit::model::{Metadata, Room};
use roomkit_ai::{AiTool, Tool, ToolError, ToolFuture, ToolResult};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{future::Future, sync::Arc};

/// Application services for the calling room. Opening the mailbox verifies access before any operation.
pub trait Mailbox: Send + Sync + 'static {
    type Context: Send + Sync;
    fn open(&self, room: &Room) -> impl Future<Output = Result<Self::Context, ToolError>> + Send;
    fn list(
        &self,
        context: &Self::Context,
        room: &Room,
    ) -> impl Future<Output = Result<Value, ToolError>> + Send;
    fn send(
        &self,
        context: &Self::Context,
        room: &Room,
        input: MessageInput,
    ) -> impl Future<Output = Result<Value, ToolError>> + Send;
}

pub fn tools<H: Mailbox>(host: Arc<H>, can_address: bool) -> Vec<Arc<dyn Tool>> {
    let mut tools: Vec<Arc<dyn Tool>> =
        vec![Arc::new(SessionTool::Send(host.clone(), can_address))];
    if can_address {
        tools.push(Arc::new(SessionTool::List(host)));
    }
    tools
}
enum SessionTool<H> {
    Send(Arc<H>, bool),
    List(Arc<H>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageInput {
    pub to: Option<String>,
    pub reply_to: Option<String>,
    pub text: String,
}

impl<H: Mailbox> Tool for SessionTool<H> {
    fn definition(&self) -> AiTool {
        let (name, description, parameters) = match self {
            Self::List(_) => (
                LIST_SESSIONS,
                "List the sessions this conversation can contact, including its delegated executor sessions. Copy the exact to address into send_message.",
                json!({"type":"object","properties":{},"additionalProperties":false}),
            ),
            Self::Send(_, true) => (
                SEND_MESSAGE,
                "Write to a session using its exact to address from list_sessions or the child_room_id returned by delegate_task. Supply text. For a reply use reply_to with the incoming message ID instead of to. Continue working after sending.",
                json!({"type":"object","required":["text"],"additionalProperties":false,"properties":{"to":{"type":"string","description":"Recipient for a new message. Leave empty when replying."},"reply_to":{"type":"string","description":"Received message ID for a reply. Leave empty for a new message."},"text":{"type":"string","maxLength":4000}}}),
            ),
            Self::Send(..) => return reply_definition(),
        };
        AiTool {
            name: name.into(),
            description: description.into(),
            parameters,
            changes_state: false,
            tags: vec![],
            defer_loading: false,
        }
    }

    fn handler(&self, name: String, args: Metadata) -> ToolFuture {
        let messages = match self {
            Self::Send(m, _) if name == SEND_MESSAGE => m.clone(),
            Self::List(m) if name == LIST_SESSIONS => m.clone(),
            _ => return Box::pin(std::future::ready(Err(ToolError::unserved(name)))),
        };
        Box::pin(async move {
            let room = roomkit_ai::current_tool_room()
                .ok_or_else(|| ToolError::refused("Missing session"))?;
            let context = messages.open(&room).await?;
            let result = if name == LIST_SESSIONS {
                if !args.is_empty() {
                    return Err(ToolError::refused("list_sessions takes no arguments"));
                }
                messages.list(&context, &room).await?
            } else {
                let input = serde_json::from_value(args.into()).map_err(|_| {
                    ToolError::refused("Use text and exactly one of to or reply_to")
                })?;
                messages.send(&context, &room, input).await?
            };
            Ok(ToolResult::Json(result))
        })
    }
}

fn reply_definition() -> AiTool {
    AiTool {
        name: SEND_MESSAGE.into(),
        description: "Reply to an incoming session message using its message_id as reply_to. Include only information intended for its sender.".into(),
        parameters: json!({"type":"object","required":["text","reply_to"],"additionalProperties":false,"properties":{"reply_to":{"type":"string"},"text":{"type":"string","maxLength":4000}}}),
        changes_state:false, tags: Vec::new(), defer_loading:false,
    }
}

pub struct WorkerReply;
impl WorkerReply {
    pub const VERB: &str = "code_reply_session_message";
}
impl Tool for WorkerReply {
    fn definition(&self) -> AiTool {
        reply_definition()
    }
    fn handler(&self, name: String, args: Metadata) -> ToolFuture {
        Box::pin(async move {
            if name != SEND_MESSAGE {
                return Err(ToolError::unserved(name));
            }
            let host = roomkit::current_turn_host()
                .ok_or_else(|| ToolError::refused("No session owner is available"))?;
            host.call(Self::VERB, Some(args))
                .await
                .map(ToolResult::Json)
                .map_err(|e| ToolError::refused(e.to_string()))
        })
    }
}
