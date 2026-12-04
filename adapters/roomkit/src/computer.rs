//! Deliver an accessibility tree as text and optional window pixels as an image.
use roomkit::model::Metadata;
use roomkit_ai::{
    AiImagePart, AiTextPart, AiTool, Tool, ToolError, ToolFuture, ToolResult, ToolResultPart,
};
use roomkit_tools_computer_use::{
    ComputerActTool, ComputerInspectWindowResult, ComputerInspectWindowTool,
};
use roomkit_tools_core::Output;
use serde::Serialize;

use crate::bridge::{ai_tool, anyone, serve_result, text_for_model, tool_error};

/// Inspect one window on the configured desktop.
#[derive(Clone, Debug)]
pub struct ComputerInspectWindow {
    tool: ComputerInspectWindowTool,
}

impl ComputerInspectWindow {
    /// Adapt the configured inspection tool.
    pub fn new(tool: ComputerInspectWindowTool) -> Self {
        Self { tool }
    }
}

impl Tool for ComputerInspectWindow {
    fn definition(&self) -> AiTool {
        ai_tool(ComputerInspectWindowTool::definition())
    }

    fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
        let tool = self.tool.clone();
        serve_result(
            "computer_inspect_window",
            name,
            arguments,
            anyone,
            move |(), input, cancel| async move {
                let output = tool
                    .call(input, &cancel)
                    .await
                    .map_err(|e| tool_error(&e))?;
                window_result(output, |state| Some(state))
            },
        )
    }
}

/// Operate one window on the selected desktop, optionally returning its state.
#[derive(Clone, Debug)]
pub struct ComputerAct {
    tool: ComputerActTool,
}

impl ComputerAct {
    /// Adapt a configured desktop action tool.
    pub fn new(tool: ComputerActTool) -> Self {
        Self { tool }
    }
}

impl Tool for ComputerAct {
    fn definition(&self) -> AiTool {
        ai_tool(ComputerActTool::definition())
    }

    fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
        let tool = self.tool.clone();
        serve_result(
            "computer_act",
            name,
            arguments,
            anyone,
            move |(), input, cancel| async move {
                let output = tool
                    .call(input, &cancel)
                    .await
                    .map_err(|e| tool_error(&e))?;
                window_result(output, |receipt| receipt.observation.as_mut())
            },
        )
    }
}

fn window_result<T: Serialize>(
    mut output: Output<T>,
    window: impl FnOnce(&mut T) -> Option<&mut ComputerInspectWindowResult>,
) -> Result<ToolResult, ToolError> {
    let image = window(&mut output.data).and_then(|state| state.screenshot.take());
    let result = text_for_model(output)?;
    let Some(image) = image else {
        return Ok(result);
    };
    let ToolResult::Text(text) = result else {
        return Ok(result);
    };
    Ok(ToolResult::Parts(vec![
        ToolResultPart::Text(AiTextPart::new(text)),
        ToolResultPart::Image(AiImagePart {
            url: image.data_url(),
            mime_type: Some(image.mime_type.as_str().to_owned()),
        }),
    ]))
}
