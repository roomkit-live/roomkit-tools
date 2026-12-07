# roomkit-tools-ocr

The `ocr` tool: transcribes a local PNG, JPEG or WebP beneath the workspace
root into text blocks with their positions, within host bounds. The tool reads
and decodes the image; an `OcrBackend` the host selects recognizes it, such as
the ones in `roomkit-tools-ocr-rusto` and `roomkit-tools-ocr-llama`. A host
creates a backend once and shares it between tools. To add an engine, implement
the trait's two methods, `identity` and `recognize`.

## Features

None.

## Example

```rust
use std::sync::Arc;

use roomkit_tools_ocr::{OcrBackend, OcrInput, OcrTool};
use tokio_util::sync::CancellationToken;

/// Transcribe `scan.png` with the host's backend, for example
/// `roomkit_tools_ocr_rusto::RustoOcr`.
async fn transcribe(backend: Arc<dyn OcrBackend>) -> Result<String, Box<dyn std::error::Error>> {
    let ocr = OcrTool::new("documents", backend).await?;
    let result = ocr
        .ocr(OcrInput::new("scan.png"), &CancellationToken::new())
        .await?;
    Ok(result.text)
}
```

## License

MIT. Part of [roomkit-tools](https://github.com/roomkit-live/roomkit-tools),
agent tools a host selects one by one, also available in Python. The
[Rust guide](https://github.com/roomkit-live/roomkit-tools/blob/main/guide/rust.md)
describes every crate.
