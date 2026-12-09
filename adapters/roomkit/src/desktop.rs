//! Deliver a screen capture as text the model reads and an image part it sees.
use roomkit::model::Metadata;
use roomkit_ai::{
    AiImagePart, AiTextPart, AiTool, Tool, ToolError, ToolFuture, ToolResult, ToolResultPart,
};
use roomkit_tools_core::Output;
use roomkit_tools_desktop::ScreenCaptureTool;

use crate::bridge::{ai_tool, anyone, serve_result, text_for_model, tool_error};

/// Look at the person's screen: the frontmost window or the main display.
///
/// The handler answers a text part and an image part of the pixels; the
/// call's structured content carries the capture's data without the image.
#[derive(Clone, Debug)]
pub struct ScreenCapture {
    tool: ScreenCaptureTool,
}

impl ScreenCapture {
    /// Adapt the configured capture tool.
    pub fn new(tool: ScreenCaptureTool) -> Self {
        Self { tool }
    }
}

impl Tool for ScreenCapture {
    fn definition(&self) -> AiTool {
        ai_tool(ScreenCaptureTool::definition())
    }

    fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
        let tool = self.tool.clone();
        serve_result(
            "screen_capture",
            name,
            arguments,
            anyone,
            move |(), input, cancel| async move {
                let output = tool
                    .call(input, &cancel)
                    .await
                    .map_err(|e| tool_error(&e))?;
                let image = output.data.image.clone();
                let mut data = serde_json::to_value(&output.data)
                    .map_err(|error| ToolError::raised(&error))?;
                if let Some(fields) = data.as_object_mut() {
                    fields.insert("image".into(), serde_json::Value::Null);
                }
                let ToolResult::Text(text) = text_for_model(Output::new(data, output.text))? else {
                    return Err(ToolError::raised(&std::io::Error::other(
                        "unexpected tool result",
                    )));
                };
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
