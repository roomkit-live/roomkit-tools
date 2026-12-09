//! The optional desktop adapters: a capture answers a text part and an image
//! part, as Python's `ScreenCapture`; the clipboard adapters answer text.
#![cfg(all(feature = "desktop", feature = "image"))]
#![expect(clippy::unwrap_used, reason = "fixture errors must fail tests")]

use std::sync::Arc;

use roomkit::model::Metadata;
use roomkit_ai::{Tool, ToolResult, ToolResultPart};
use roomkit_tools_core::Output;
use roomkit_tools_desktop::{
    ClipboardReadInput, ClipboardReadResult, ClipboardReadTool, DesktopBackend, DesktopFuture,
    ScreenCaptureInput, ScreenCaptureResult, ScreenCaptureTarget, ScreenCaptureTool,
};
use roomkit_tools_image::{ImageMime, ImagePayload};
use roomkit_tools_roomkit::{ClipboardRead, ScreenCapture};
use tokio_util::sync::CancellationToken;

/// A desktop whose screen is one fixed image and whose clipboard holds "copied".
#[derive(Debug)]
struct Fixed;

impl DesktopBackend for Fixed {
    fn capture_screen<'a>(
        &'a self,
        arguments: ScreenCaptureInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ScreenCaptureResult> {
        Box::pin(async move {
            Ok(Output::new(
                ScreenCaptureResult {
                    target: arguments.target,
                    application: Some("Notes".into()),
                    title: None,
                    original_width: 1,
                    original_height: 1,
                    width: 1,
                    height: 1,
                    resized: false,
                    image: ImagePayload {
                        mime_type: ImageMime::Png,
                        base64: "iVBORw0KGgo=".into(),
                    },
                },
                "Captured the frontmost window of Notes, 1x1 pixels.\n",
            ))
        })
    }

    fn read_clipboard<'a>(
        &'a self,
        _arguments: ClipboardReadInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ClipboardReadResult> {
        Box::pin(async {
            Ok(Output::new(
                ClipboardReadResult {
                    text: "copied".into(),
                    truncated: false,
                },
                "copied\n",
            ))
        })
    }
}

fn no_arguments() -> Metadata {
    serde_json::from_value(serde_json::json!({})).unwrap()
}

#[tokio::test]
async fn a_capture_answers_its_text_and_an_image_part() {
    let backend: Arc<dyn DesktopBackend> = Arc::new(Fixed);
    let capture = ScreenCapture::new(ScreenCaptureTool::new(backend));
    assert_eq!(capture.definition().name, "screen_capture");
    let ToolResult::Parts(parts) = capture
        .handler("screen_capture".into(), no_arguments())
        .await
        .unwrap()
    else {
        panic!("a capture answers parts");
    };
    let [ToolResultPart::Text(text), ToolResultPart::Image(image)] = parts.as_slice() else {
        panic!("a text part, then an image part");
    };
    assert_eq!(
        text.text,
        "Captured the frontmost window of Notes, 1x1 pixels.\n"
    );
    assert_eq!(image.url, "data:image/png;base64,iVBORw0KGgo=");
    assert_eq!(image.mime_type.as_deref(), Some("image/png"));
    assert!(matches!(
        ScreenCaptureTarget::default(),
        ScreenCaptureTarget::Window
    ));
}

#[tokio::test]
async fn the_clipboard_answers_text_and_another_name_is_unserved() {
    let backend: Arc<dyn DesktopBackend> = Arc::new(Fixed);
    let read = ClipboardRead::new(ClipboardReadTool::new(backend));
    let served = read.handler("clipboard_read".into(), no_arguments()).await;
    assert!(matches!(served, Ok(ToolResult::Text(ref text)) if text == "copied\n"));
    let unserved = read.handler("clipboard_write".into(), no_arguments()).await;
    assert!(unserved.is_err());
}
