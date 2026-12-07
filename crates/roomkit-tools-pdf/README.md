# roomkit-tools-pdf

The `pdf_read` tool: reads a local PDF beneath the workspace root, page by page,
within host bounds. It returns the text, the page count and what the document
says about itself (title, author, dates). Reading is done by
[sealwax](https://github.com/sealwax/sealwax), which is built for files nobody
vouches for.

Pages without text, such as scans, come back empty unless the host selects an
`OcrBackend`, for example one from `roomkit-tools-ocr-rusto` or
`roomkit-tools-ocr-llama`. Each page says whether its text is the document's own
or was recognized.

## Features

None.

## Example

```rust
use std::sync::Arc;

use roomkit_tools_ocr::OcrBackend;
use roomkit_tools_pdf::{PdfReadInput, PdfReadTool};
use tokio_util::sync::CancellationToken;

/// Read `report.pdf`, recognizing its scanned pages with the host's backend.
async fn read(backend: Arc<dyn OcrBackend>) -> Result<String, Box<dyn std::error::Error>> {
    let pdf = PdfReadTool::new("documents").await?.with_ocr_backend(backend)?;
    let result = pdf
        .read(PdfReadInput::new("report.pdf"), &CancellationToken::new())
        .await?;
    println!("{:?}, {} pages", result.data.info.title, result.data.page_count);
    Ok(result.text)
}
```

## License

MIT. Part of [roomkit-tools](https://github.com/roomkit-live/roomkit-tools),
agent tools a host selects one by one, also available in Python. The
[Rust guide](https://github.com/roomkit-live/roomkit-tools/blob/main/guide/rust.md)
describes every crate.
