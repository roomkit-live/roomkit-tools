//! The models directory and the defaults Python's `RustoOcr` takes.
use std::sync::Arc;

use roomkit_tools_core::ToolError;
use roomkit_tools_ocr::{OcrBackend, OcrInput, OcrTool};
use roomkit_tools_ocr_rusto::{RustoConfig, RustoOcr};
use tokio_util::sync::CancellationToken;

#[test]
fn a_models_directory_takes_python_defaults() {
    let config = RustoConfig::new("models");
    assert_eq!(config.models, std::path::Path::new("models"));
    assert_eq!(config.model_name, "ppocrv6");
    assert_eq!(config.threads, 2);
    assert_eq!(config.detection_max_edge, 960);
}

#[test]
fn json_with_the_models_alone_takes_the_same_defaults() {
    let config: RustoConfig = serde_json::from_str(r#"{"models": "models"}"#).unwrap();
    assert_eq!(config.model_name, "ppocrv6");
    assert_eq!(config.threads, 2);
    assert_eq!(config.detection_max_edge, 960);
}

#[tokio::test]
async fn models_are_read_from_their_names_at_the_first_call_and_again_after_a_failure() {
    let root = tempfile::tempdir().unwrap();
    image::RgbImage::new(8, 8)
        .save(root.path().join("page.png"))
        .unwrap();
    let backend = Arc::new(RustoOcr::new(RustoConfig::new(root.path())).unwrap());
    let tool = OcrTool::new(root.path(), Arc::<RustoOcr>::clone(&backend))
        .await
        .unwrap();
    let ocr = async || {
        tool.ocr(OcrInput::new("page.png"), &CancellationToken::new())
            .await
    };
    assert!(matches!(ocr().await, Err(ToolError::Io { .. })));
    for name in ["det.onnx", "rec.onnx", "dict.txt"] {
        std::fs::write(root.path().join(name), "not a model").unwrap();
    }
    // Every file is found and read; only the model bytes are refused.
    assert!(matches!(
        ocr().await,
        Err(ToolError::UnsupportedResource(_))
    ));
    let identity = backend.identity();
    assert_eq!(
        (&*identity.provider, &*identity.model),
        ("rusto", "ppocrv6")
    );
    assert_eq!(identity.revision, None);
}
