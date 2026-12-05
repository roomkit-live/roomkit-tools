//! Plan mode requests, including verification of the revision approved by the person.
use roomkit::model::{Metadata, ToolCall};
use roomkit_ai::{AiTool, Tool, ToolError, ToolFuture, ToolResult, current_tool_call};
use roomkit_tools_plans::{Plan, PlanScope};
use serde::Deserialize;
use serde_json::json;
use std::{future::Future, sync::Arc};
pub const ENTER: &str = "plan_mode_enter";
pub const EXIT: &str = "plan_mode_exit";

pub trait ModeHost: Clone + Send + Sync + 'static {
    fn enter(&self, room: &str);
    fn exit(&self, room: &str);
    fn plan(
        &self,
        scope: &PlanScope,
        id: &str,
    ) -> impl Future<Output = Result<Plan, String>> + Send;
}
#[derive(Clone)]
struct Modes<H> {
    host: H,
}
pub fn tools<H: ModeHost>(host: H) -> [Arc<dyn Tool>; 2] {
    [ENTER, EXIT].map(|name| -> Arc<dyn Tool> {
        Arc::new(ModeTool {
            tools: Modes { host: host.clone() },
            name,
        })
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnterInput {
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExitInput {
    #[serde(default)]
    plan_id: Option<String>,
    /// Set by the gate to the revision the user approved.
    #[serde(default)]
    revision: Option<u64>,
}

impl<H: ModeHost> Modes<H> {
    fn enter(&self, scope: &PlanScope, call: &ToolCall) -> Result<ToolResult, ToolError> {
        let input: EnterInput = roomkit_ai::arguments(call)?;
        self.host.enter(&scope.room_id);
        Ok(ToolResult::Json(json!({
            "mode": "plan",
            "reason": input.reason,
            "next": "The mode is now Plan; it replaces any earlier mode instruction in this turn. Explore and write the plan with the plan tools, without changing the project or running commands, then call plan_mode_exit for the user's approval."
        })))
    }

    async fn exit(&self, scope: &PlanScope, call: &ToolCall) -> Result<ToolResult, ToolError> {
        let input: ExitInput = roomkit_ai::arguments(call)?;
        let (Some(id), Some(approved)) = (input.plan_id, input.revision) else {
            return Err(ToolError::refused(
                "plan_mode_exit runs only once the user approved a plan",
            ));
        };
        let plan = self
            .host
            .plan(scope, &id)
            .await
            .map_err(|error| ToolError::refused(error.to_string()))?;
        if plan.revision != approved {
            return Err(ToolError::refused(
                "The plan changed while the user was approving it, so it was not approved and the mode is still Plan. Call plan_mode_exit again for the current plan.",
            ));
        }
        self.host.exit(&scope.room_id);
        Ok(ToolResult::Json(json!({
            "mode": "ask",
            "approved_plan_id": plan.plan_id,
            "approved_revision": plan.revision,
            "next": "The user approved this plan and the mode is now Ask; it replaces the Plan instruction earlier in this turn. Implement the plan now. Each change and command still asks for approval."
        })))
    }
}

/// One mode tool: entering Plan, or leaving it.
struct ModeTool<H> {
    tools: Modes<H>,
    name: &'static str,
}

impl<H: ModeHost> Tool for ModeTool<H> {
    fn definition(&self) -> AiTool {
        if self.name == ENTER {
            AiTool {
                name: ENTER.into(),
                description: "Ask the user to move this conversation to Plan mode before substantial or ambiguous work: several files, several possible approaches, an architecture choice. Not for a small, clear change. The user approves or refuses (in Yolo it applies at once); in Plan you explore and write a plan with the plan tools, without changing the project or running commands.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "reason": {"type": "string", "maxLength": 1000, "description": "Why this task needs a plan first, shown to the user."}
                    },
                    "required": ["reason"],
                    "additionalProperties": false
                }),
                tags: Vec::new(),
                changes_state: false,
                defer_loading: false,
            }
        } else {
            AiTool {
                name: EXIT.into(),
                description: "In Plan mode, ask the user to approve a written plan and move this conversation to Ask mode to implement it. The user sees the stored plan, not your summary. Give plan_id; it may be omitted only when this conversation has a single plan. Approved, you implement it, each change still asking for approval; otherwise you stay in Plan and refine it.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "plan_id": {"type": "string", "description": "The plan to approve; required when this conversation has several plans."},
                        "revision": {"type": "integer", "minimum": 0, "description": "Set by the application to the revision the user approved; omit it."}
                    },
                    "additionalProperties": false
                }),
                tags: Vec::new(),
                changes_state: false,
                defer_loading: false,
            }
        }
    }

    fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
        if name != self.name {
            let unserved = ToolError::unserved(format!("'{}' does not serve '{name}'", self.name));
            return Box::pin(async move { Err(unserved) });
        }
        let call = current_tool_call();
        let scope = call.as_ref().and_then(|call| {
            Some(PlanScope {
                room_id: call.room_id.as_ref()?.to_string(),
                caller_id: call.channel_id.as_ref()?.to_string(),
            })
        });
        let id = call.map(|call| call.tool_call_id).unwrap_or_default();
        let call = ToolCall::new(id, name, arguments);
        let tools = self.tools.clone();
        Box::pin(async move {
            let scope = scope.ok_or_else(|| {
                ToolError::refused("mode tools require a conversation and an acting agent")
            })?;
            if call.name == ENTER {
                tools.enter(&scope, &call)
            } else {
                tools.exit(&scope, &call).await
            }
        })
    }
}
