//! OCR contract, limits, deadline and cancellation checks.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "test assertions and temporary fixtures"
)]
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use roomkit_tools_core::ToolError;
use roomkit_tools_image::DecodedImage;
use roomkit_tools_ocr::*;
use tokio_util::sync::CancellationToken;

#[derive(Debug)]
struct Fixture {
    calls: Arc<AtomicUsize>,
    text: String,
    /// Told that a first call started, which then never ends.
    stuck: Option<Arc<tokio::sync::Notify>>,
    invalid_score: bool,
    count: usize,
}

impl OcrBackend for Fixture {
    fn identity(&self) -> OcrIdentity {
        OcrIdentity {
            provider: "fixture".into(),
            model: "pixels".into(),
            revision: None,
        }
    }
    fn recognize<'a>(&'a self, image: DecodedImage, _: &'a CancellationToken) -> OcrFuture<'a> {
        Box::pin(async move {
            let first = self.calls.fetch_add(1, Ordering::SeqCst) == 0;
            if let Some(started) = self.stuck.as_ref().filter(|_| first) {
                started.notify_one();
                std::future::pending::<()>().await;
            }
            assert_eq!(
                image.pixels.len(),
                image.width as usize * image.height as usize * 3
            );
            Ok(vec![
                OcrBlock {
                    text: self.text.clone(),
                    score: Some(if self.invalid_score { f32::NAN } else { 0.9 }),
                    polygon: [OcrPoint { x: 0.0, y: 0.0 }; 4]
                };
                self.count
            ])
        })
    }
}

fn fixture() -> Fixture {
    Fixture {
        calls: Arc::new(AtomicUsize::new(0)),
        text: "café".into(),
        stuck: None,
        invalid_score: false,
        count: 2,
    }
}
fn input(path: &str) -> OcrInput {
    OcrInput::new(path)
}
fn fixture_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    image::RgbImage::from_pixel(3, 2, image::Rgb([255, 255, 255]))
        .save(root.path().join("image.png"))
        .unwrap();
    root
}

#[tokio::test]
async fn geometry_revisions_limits_and_source_integrity() {
    let root = fixture_root();
    let original = std::fs::read(root.path().join("image.png")).unwrap();
    let backend = fixture();
    let calls = Arc::clone(&backend.calls);
    let tool = OcrTool::new(root.path(), Arc::new(backend)).await.unwrap();
    let cancel = CancellationToken::new();
    let mut request = input("image.png");
    request.rotation_degrees = 90;
    let result = tool.ocr(request.clone(), &cancel).await.unwrap();
    assert_eq!((result.data.width, result.data.height), (2, 3));
    assert_eq!(result.data.text, "café\ncafé");
    assert_eq!(result.data.blocks.len(), 2);
    assert!(!result.data.truncated);
    assert!(result.data.revision.starts_with("sha256:"));
    request.expected_revision = Some(result.data.revision);
    tool.ocr(request.clone(), &cancel).await.unwrap();
    request.expected_revision = Some(format!("sha256:{}", "0".repeat(64)));
    assert!(matches!(
        tool.ocr(request, &cancel).await,
        Err(ToolError::AccessRefused(_))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let limited = tool
        .clone()
        .with_limits(OcrLimits {
            max_blocks: 1,
            ..Default::default()
        })
        .unwrap();
    let result = limited.ocr(input("image.png"), &cancel).await.unwrap();
    assert_eq!(result.data.omitted_blocks, 1);
    assert!(result.data.truncated);
    assert_eq!(result.data.text, "café");
    let tiny = tool
        .with_limits(OcrLimits {
            max_pixels: 5,
            ..Default::default()
        })
        .unwrap();
    assert!(matches!(
        tiny.ocr(input("image.png"), &cancel).await,
        Err(ToolError::LimitExceeded(_))
    ));
    assert_eq!(
        std::fs::read(root.path().join("image.png")).unwrap(),
        original
    );
}

#[tokio::test]
async fn path_input_and_backend_failures_remain_explicit() {
    let root = fixture_root();
    let outside = fixture_root();
    let tool = OcrTool::new(root.path(), Arc::new(fixture()))
        .await
        .unwrap();
    let cancel = CancellationToken::new();
    assert!(matches!(
        tool.ocr(
            input(outside.path().join("image.png").to_str().unwrap()),
            &cancel
        )
        .await,
        Err(ToolError::AccessRefused(_))
    ));
    assert!(matches!(
        tool.ocr(input("."), &cancel).await,
        Err(ToolError::UnsupportedResource(_))
    ));
    std::fs::write(root.path().join("bad.png"), b"bad").unwrap();
    assert!(matches!(
        tool.ocr(input("bad.png"), &cancel).await,
        Err(ToolError::UnsupportedResource(_))
    ));
    let mut request = input("image.png");
    request.rotation_degrees = 45;
    assert!(matches!(
        tool.ocr(request, &cancel).await,
        Err(ToolError::InvalidInput(_))
    ));
    let mut invalid = fixture();
    invalid.invalid_score = true;
    let tool = OcrTool::new(root.path(), Arc::new(invalid)).await.unwrap();
    assert!(matches!(
        tool.ocr(input("image.png"), &cancel).await,
        Err(ToolError::UnsupportedResource(_))
    ));
}

#[tokio::test]
async fn returned_text_is_bounded_even_for_one_huge_block() {
    let root = fixture_root();
    let mut backend = fixture();
    backend.text = "a".repeat(10_000);
    let tool = OcrTool::new(root.path(), Arc::new(backend))
        .await
        .unwrap()
        .with_limits(OcrLimits {
            max_output_bytes: 2048,
            ..Default::default()
        })
        .unwrap();
    let result = tool
        .ocr(input("image.png"), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(result.data.omitted_blocks, 2);
    assert!(result.data.blocks.is_empty() && result.data.truncated);
    assert_eq!(result.data.text, "");
}

#[tokio::test]
async fn the_output_budget_counts_each_block_s_text_once() {
    // A dense page: 200 blocks of 99 bytes, 20 KB of text with newlines.
    // Counted three times with its geometry, it filled 64 KiB and lost blocks.
    let root = fixture_root();
    let mut backend = fixture();
    backend.text = "x".repeat(99);
    backend.count = 200;
    let tool = OcrTool::new(root.path(), Arc::new(backend)).await.unwrap();
    let cancel = CancellationToken::new();
    let result = tool.ocr(input("image.png"), &cancel).await.unwrap();
    assert_eq!(result.data.blocks.len(), 200);
    assert!(!result.data.truncated);
    assert_eq!(result.data.omitted_blocks, 0);
    let whole = 200 * 100 - 1;
    assert_eq!(result.data.text.len(), whole);
    // The budget is the returned text: a byte short drops the last block whole.
    for (max_output_bytes, kept) in [(whole, 200), (whole - 1, 199)] {
        let result = tool
            .clone()
            .with_limits(OcrLimits {
                max_output_bytes,
                ..Default::default()
            })
            .unwrap()
            .ocr(input("image.png"), &cancel)
            .await
            .unwrap();
        assert_eq!(result.data.blocks.len(), kept);
        assert_eq!(result.data.omitted_blocks, 200 - kept);
        assert_eq!(result.data.truncated, kept < 200);
        assert_eq!(result.data.text.len(), kept * 100 - 1);
    }
}

#[tokio::test]
async fn the_envelope_stays_within_its_documented_bound() {
    // Text full of quotes, which JSON doubles: the envelope's worst ordinary
    // case. The documented bound is three times the escaped text, plus about
    // 150 bytes of geometry per block, plus the metadata.
    let root = fixture_root();
    let mut backend = fixture();
    backend.text = "\"".repeat(99);
    backend.count = 200;
    let tool = OcrTool::new(root.path(), Arc::new(backend)).await.unwrap();
    let result = tool
        .ocr(input("image.png"), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(result.data.blocks.len(), 200);
    let text = result.data.text.len();
    let escaped = serde_json::to_string(&result.data.text).unwrap().len();
    let envelope = serde_json::to_vec(&result).unwrap().len();
    assert!(envelope > 5 * text, "{envelope} for {text} bytes of text");
    assert!(
        envelope <= 3 * escaped + 200 * 150 + 1024,
        "{envelope} for {escaped} escaped bytes"
    );
}

#[tokio::test]
async fn cancellation_and_the_deadline_end_the_recognition_and_free_the_tool() {
    for cancelled in [true, false] {
        let root = fixture_root();
        let mut backend = fixture();
        let started = Arc::new(tokio::sync::Notify::new());
        backend.stuck = Some(Arc::clone(&started));
        let calls = Arc::clone(&backend.calls);
        let tool = OcrTool::new(root.path(), Arc::new(backend)).await.unwrap();
        let cancel = CancellationToken::new();
        let timeout = |ms| OcrInput {
            timeout_ms: std::num::NonZeroU64::new(ms),
            ..input("image.png")
        };
        let stuck = tokio::spawn({
            let (tool, cancel) = (tool.clone(), cancel.clone());
            let request = timeout(if cancelled { 60_000 } else { 500 });
            async move { tool.ocr(request, &cancel).await }
        });
        started.notified().await;
        // Clones run one call at a time, and the wait counts in the deadline.
        assert!(matches!(
            tool.ocr(timeout(20), &CancellationToken::new()).await,
            Err(ToolError::LimitExceeded(_))
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        if cancelled {
            cancel.cancel();
        }
        match stuck.await.unwrap() {
            Err(ToolError::Cancelled) => assert!(cancelled),
            Err(ToolError::LimitExceeded(_)) => assert!(!cancelled),
            other => panic!("{other:?}"),
        }
        tool.ocr(input("image.png"), &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}

#[tokio::test]
async fn a_backend_without_an_identity_is_refused() {
    #[derive(Debug)]
    struct Anonymous;
    impl OcrBackend for Anonymous {
        fn identity(&self) -> OcrIdentity {
            OcrIdentity {
                provider: String::new(),
                model: "pixels".into(),
                revision: None,
            }
        }
        fn recognize<'a>(&'a self, _: DecodedImage, _: &'a CancellationToken) -> OcrFuture<'a> {
            Box::pin(async { Ok(vec![]) })
        }
    }
    let root = fixture_root();
    assert!(matches!(
        OcrTool::new(root.path(), Arc::new(Anonymous)).await,
        Err(ToolError::InvalidInput(_))
    ));
}

#[tokio::test]
async fn results_name_the_image_relative_to_the_workspace() {
    let root = fixture_root();
    std::fs::create_dir(root.path().join("scans")).unwrap();
    std::fs::copy(
        root.path().join("image.png"),
        root.path().join("scans/page.png"),
    )
    .unwrap();
    let tool = OcrTool::new(root.path(), Arc::new(fixture()))
        .await
        .unwrap();
    let cancel = CancellationToken::new();
    let absolute = root.path().join("image.png");
    for (request, expected) in [
        ("image.png", "image.png"),
        ("scans/page.png", "scans/page.png"),
        (absolute.to_str().unwrap(), "image.png"),
    ] {
        let result = tool.ocr(input(request), &cancel).await.unwrap();
        assert_eq!(result.data.path, expected);
        assert!(result.text.starts_with(&format!("OCR {expected:?}")));
        let revision = format!("revision={}", result.data.revision);
        assert!(result.text.contains(&revision), "{}", result.text);
    }
}

#[tokio::test]
async fn a_timeout_above_the_host_maximum_is_refused_with_it() {
    let root = fixture_root();
    let tool = OcrTool::new(root.path(), Arc::new(fixture()))
        .await
        .unwrap()
        .with_limits(OcrLimits {
            default_timeout_ms: 1_000,
            max_timeout_ms: 1_000,
            ..OcrLimits::default()
        })
        .unwrap();
    let mut above = input("image.png");
    above.timeout_ms = std::num::NonZeroU64::new(1_001);
    match tool.ocr(above, &CancellationToken::new()).await {
        Err(ToolError::InvalidInput(message)) => {
            assert_eq!(message, "timeout_ms exceeds the host maximum of 1000 ms");
        }
        other => panic!("{other:?}"),
    }
    let mut at = input("image.png");
    at.timeout_ms = std::num::NonZeroU64::new(1_000);
    assert!(tool.ocr(at, &CancellationToken::new()).await.is_ok());
}

/// A project whose `private` directory is excluded, but for `private/shared`,
/// and another directory the host adds.
#[cfg(unix)]
#[tokio::test]
async fn a_scope_adds_directories_and_keeps_excluded_ones_private() {
    let tree = tempfile::tempdir().unwrap();
    let tree = tree.path().canonicalize().unwrap();
    let [project, extra] = ["project", "extra"].map(|name| tree.join(name));
    let private = project.join("private");
    let shared = private.join("shared");
    for directory in [&project, &extra, &private, &shared] {
        std::fs::create_dir(directory).unwrap();
        image::RgbImage::new(3, 2)
            .save(directory.join("image.png"))
            .unwrap();
    }
    std::os::unix::fs::symlink(&private, project.join("link")).unwrap();
    let tool = OcrTool::new(&project, Arc::new(fixture())).await.unwrap();
    let cancel = CancellationToken::new();
    let roots = [&extra, &shared].map(|root| (root.clone(), root.clone()));
    let scoped = tool.scoped(&roots, std::slice::from_ref(&private));
    let spelled = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    let [added, granted, secret] =
        [&extra, &shared, &private].map(|root| spelled(&root.join("image.png")));
    for path in ["image.png", &added, &granted] {
        let result = scoped.ocr(input(path), &cancel).await.unwrap();
        assert_eq!(
            (result.data.path.as_str(), result.data.blocks.len()),
            (path, 2)
        );
    }
    for path in [
        "private/image.png",
        "private/missing",
        "link/image.png",
        &secret,
    ] {
        let result = scoped.ocr(input(path), &cancel).await;
        assert!(
            matches!(result, Err(ToolError::AccessRefused(_))),
            "{path}: {result:?}"
        );
    }
    // The tool it comes from keeps its own scope.
    assert!(tool.ocr(input(&secret), &cancel).await.is_ok());
    assert!(tool.ocr(input(&added), &cancel).await.is_err());
}
