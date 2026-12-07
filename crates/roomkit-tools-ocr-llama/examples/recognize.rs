//! Opt-in real-model smoke test, against a `llama-server` the host runs.
#![allow(
    clippy::print_stdout,
    reason = "example emits the observed tool envelope"
)]
use std::sync::Arc;

use roomkit_tools_ocr::{OcrInput, OcrTool};
use roomkit_tools_ocr_llama::{LlamaOcr, LlamaOcrConfig};
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let endpoint = args.next().ok_or("expected llama-server base URL")?;
    let root = args.next().ok_or("expected image workspace")?;
    let path = args.next().ok_or("expected image path")?;
    let backend = LlamaOcr::new(LlamaOcrConfig::new(endpoint))?;
    let tool = OcrTool::new(root, Arc::new(backend)).await?;
    let output = tool
        .ocr(OcrInput::new(path), &CancellationToken::new())
        .await?;
    println!("{}", serde_json::to_string(&output)?);
    Ok(())
}
