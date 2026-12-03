//! Deliver an accessibility tree as text and optional window pixels as an image.
use roomkit::model::Metadata;
use roomkit_ai::{AiImagePart, AiTextPart, AiTool, Tool, ToolFuture, ToolResult, ToolResultPart};
use roomkit_tools_computer_use::ComputerInspectWindowTool;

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
                let mut output = tool
                    .call(input, &cancel)
                    .await
                    .map_err(|e| tool_error(&e))?;
                let Some(image) = output.data.screenshot.take() else {
                    return text_for_model(output);
                };
                let text = output.text.clone();
                text_for_model(output)?;
                Ok(ToolResult::Parts(vec![
                    ToolResultPart::Text(AiTextPart::new(text)),
                    ToolResultPart::Image(AiImagePart {
                        url: image.data_url(),
                        mime_type: Some(image.mime_type.as_str().to_owned()),
                    }),
                ]))
            },
        )
    }
}
