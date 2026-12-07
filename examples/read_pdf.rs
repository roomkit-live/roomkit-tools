//! Read a PDF's information, text and table; its scanned pages need a backend.
#![forbid(unsafe_code)]
#![expect(clippy::print_stdout, reason = "an executable example prints pages")]

use roomkit_tools_pdf::{PdfReadInput, PdfReadTool, PdfTextSource};
use tokio_util::sync::CancellationToken;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let fixture = include_bytes!("../crates/roomkit-tools-pdf/tests/fixtures/report.pdf");
    std::fs::write(root.path().join("report.pdf"), fixture)?;
    let tool = PdfReadTool::new(root.path()).await?;
    let result = tool
        .read(PdfReadInput::new("report.pdf"), &CancellationToken::new())
        .await?;
    assert_eq!(result.data.info.title.as_deref(), Some("Shipping report"));
    assert_eq!((result.data.page_count, result.data.pages.len()), (5, 5));
    assert!(result.text.contains("Notebook\t2\t20.00"));
    // Select an engine with `with_ocr_backend` to read these too.
    let without_text = result.data.pages.iter();
    let without_text = without_text.filter(|page| page.source == PdfTextSource::None);
    assert_eq!(without_text.count(), 2);
    print!("{}", result.text);
    Ok(())
}
