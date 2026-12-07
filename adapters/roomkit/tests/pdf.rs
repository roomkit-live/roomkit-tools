//! The optional PDF adapter exposes the shared schema, pages and failures.
#![cfg(feature = "pdf")]
use roomkit::model::Metadata;
use roomkit_ai::{Tool, ToolError};
use roomkit_tools_pdf::PdfReadTool;
use roomkit_tools_roomkit::PdfRead;
use serde_json::{from_value, json};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/roomkit-tools-pdf/tests/fixtures"
);

#[tokio::test]
async fn schema_pages_and_declined_calls() {
    let tool = PdfRead::new(PdfReadTool::new(FIXTURES).await.unwrap());
    let native = PdfReadTool::definition();
    assert_eq!(tool.definition().name, "pdf_read");
    assert_eq!(tool.definition().parameters, native.input_schema);
    let page = json!({"path": "report.pdf", "offset": 2, "limit": 1});
    let page: Metadata = from_value(page).unwrap();
    let served = tool.handler("pdf_read".into(), page.clone()).await.unwrap();
    let served = format!("{served:?}");
    assert!(served.contains("Notebook") && served.contains("next_offset=3"));
    // The host gave no OCR backend.
    let recognize = from_value(json!({"path": "report.pdf", "ocr": true})).unwrap();
    assert!(matches!(
        tool.handler("pdf_read".into(), recognize).await,
        Err(ToolError::Refused(_))
    ));
    assert!(matches!(
        tool.handler("read".into(), page).await,
        Err(ToolError::UnservedToolCall(_))
    ));
}
