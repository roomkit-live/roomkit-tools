//! Scope telephone operations to the actual caller and tool invocation.

use roomkit::model::Metadata;
use roomkit_ai::{AiTool, Tool, ToolError, ToolFuture, current_tool_call};
use roomkit_tools_telephony::{
    TelephonyBlindTransferTool, TelephonyCallTool, TelephonyGetCallStatusTool, TelephonyHangupTool,
    TelephonyScope, TelephonySendDtmfTool,
};

use crate::bridge::{ai_tool, current_caller, serve, tool_error};

fn scope() -> Result<TelephonyScope, ToolError> {
    let (room_id, caller_id) = current_caller("telephony")?;
    let call = current_tool_call().ok_or_else(|| ToolError::refused("missing tool call"))?;
    Ok(TelephonyScope {
        room_id,
        caller_id,
        request_id: call.tool_call_id,
    })
}

macro_rules! adapter {
    ($name:ident, $tool:ident, $wire:literal) => {
        #[doc = concat!("Select `", $wire, "` with trusted invocation scope.")]
        #[derive(Clone, Debug)]
        pub struct $name {
            tool: $tool,
        }
        impl $name {
            /// Use a configured tool on a shared telephony backend.
            pub fn new(tool: $tool) -> Self {
                Self { tool }
            }
        }
        impl Tool for $name {
            fn definition(&self) -> AiTool {
                ai_tool($tool::definition())
            }
            fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
                let tool = self.tool.clone();
                serve(
                    $wire,
                    name,
                    arguments,
                    scope,
                    move |caller, input, cancel| async move {
                        tool.call(&caller, input, &cancel)
                            .await
                            .map_err(|e| tool_error(&e))
                    },
                )
            }
        }
    };
}

adapter!(TelephonyCall, TelephonyCallTool, "telephony_call");
adapter!(
    TelephonyGetCallStatus,
    TelephonyGetCallStatusTool,
    "telephony_get_call_status"
);
adapter!(TelephonyHangup, TelephonyHangupTool, "telephony_hangup");
adapter!(
    TelephonySendDtmf,
    TelephonySendDtmfTool,
    "telephony_send_dtmf"
);
adapter!(
    TelephonyBlindTransfer,
    TelephonyBlindTransferTool,
    "telephony_blind_transfer"
);
