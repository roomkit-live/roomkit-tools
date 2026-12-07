# roomkit-tools-ocr-llama

An OCR engine for `roomkit-tools-ocr` that uses a vision model served by
llama.cpp's `llama-server`. It supports Baidu's
[Unlimited-OCR](https://huggingface.co/baidu/Unlimited-OCR) (version 1), which
also transcribes tables and formulas. The host runs the server; nothing is
downloaded or started. See the
[OCR guide](https://github.com/roomkit-live/roomkit-tools/blob/main/guide/ocr.md)
for the model files, the server's command line and the limits of the model.

## Features

None.

## Example

```rust,no_run
use std::sync::Arc;

use roomkit_tools_ocr::{OcrInput, OcrTool};
use roomkit_tools_ocr_llama::{LlamaOcr, LlamaOcrConfig};
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let backend = LlamaOcr::new(LlamaOcrConfig::new("http://127.0.0.1:8080"))?;
    let ocr = OcrTool::new("documents", Arc::new(backend)).await?;
    let result = ocr
        .ocr(OcrInput::new("scan.png"), &CancellationToken::new())
        .await?;
    print!("{}", result.text);
    Ok(())
}
```

## License

MIT. Part of [roomkit-tools](https://github.com/roomkit-live/roomkit-tools),
agent tools a host selects one by one, also available in Python. The
[Rust guide](https://github.com/roomkit-live/roomkit-tools/blob/main/guide/rust.md)
describes every crate.
