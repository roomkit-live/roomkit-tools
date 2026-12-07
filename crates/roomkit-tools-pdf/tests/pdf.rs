//! Pages, document information, recognition, bounds and refusals of `pdf_read`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test assertions and temporary fixtures"
)]
use std::collections::BTreeMap;
use std::num::{NonZeroU64, NonZeroUsize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use roomkit_tools_core::ToolError;
use roomkit_tools_image::DecodedImage;
use roomkit_tools_ocr::{OcrBackend, OcrBlock, OcrFuture, OcrIdentity, OcrPoint};
use roomkit_tools_pdf::*;
use sealwax_annots::{Shape, TextAnchor, draw_shapes, insert_image};
use sealwax_core::{Cipher, Document, Encrypt, Rect, SaveOptions};
use tokio_util::sync::CancellationToken;

/// `report.pdf`: text, a table, a scan, a blank page, and a scan with a stamp.
/// Also read by the Python tests.
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

const TABLE: &str = "Item\tQuantity\tPrice\nNotebook\t2\t20.00\nPencil\t1\t10.00";

fn write(document: &mut Document, page: usize, at: [f64; 2], text: &str) {
    let shape = Shape::Text {
        at,
        text: text.into(),
        font: "Helvetica".into(),
        size: 12.0,
        color: [0.0; 3],
        angle: 0.0,
        opacity: 1.0,
        anchor: TextAnchor::Start,
    };
    draw_shapes(document, page, &[shape]).unwrap();
}

fn save(document: &Document, path: &Path) {
    std::fs::write(path, document.save(&SaveOptions::default()).unwrap()).unwrap();
}

/// Run after a change to the fixture, from the repository:
/// `cargo test -p roomkit-tools-pdf -- --ignored`.
#[test]
#[ignore = "writes the committed fixture"]
fn write_the_fixture() {
    let mut document = Document::empty().unwrap();
    for _ in 0..5 {
        document.add_page(612.0, 792.0).unwrap();
    }
    write(&mut document, 0, [72.0, 72.0], "Shipping report");
    let prose = "Every order left the café on Monday.\nNone was returned.";
    write(&mut document, 0, [72.0, 120.0], prose);
    for (row, line) in (0_u8..).zip(TABLE.lines()) {
        for (column, cell) in (0_u8..).zip(line.split('\t')) {
            let at = [
                72.0 + 150.0 * f64::from(column),
                72.0 + 16.0 * f64::from(row),
            ];
            write(&mut document, 1, at, cell);
        }
    }
    let scan = fixtures().join("../../../../tests/fixtures/ocr/page.png");
    let scan = std::fs::read(scan).unwrap();
    for page in [2, 4] {
        let area = Rect::from_corners(36.0, 400.0, 576.0, 756.0);
        insert_image(&mut document, page, area, &scan, true).unwrap();
    }
    write(&mut document, 4, [72.0, 30.0], "Envelope 7F3A");
    let info = [
        ("Title", "Shipping report"),
        ("Author", "Dépôt \"Nord\""),
        ("CreationDate", "D:20260131120000+01'00'"),
        ("Subject", "  "),
    ];
    let info = info.map(|(key, value)| (key.to_owned(), value.to_owned()));
    document.set_info(&BTreeMap::from(info)).unwrap();
    save(&document, &fixtures().join("report.pdf"));
}

/// Answers each picture with its number, and keeps their sizes.
#[derive(Debug, Default)]
struct Backend {
    images: Mutex<Vec<(u32, u32)>>,
    /// The picture whose recognition fails, from 1.
    fails: Option<usize>,
    /// Told that a first call started, which then never ends.
    stuck: Option<Arc<tokio::sync::Notify>>,
}

impl Backend {
    fn images(&self) -> Vec<(u32, u32)> {
        self.images.lock().unwrap().clone()
    }
}

impl OcrBackend for Backend {
    fn identity(&self) -> OcrIdentity {
        OcrIdentity {
            provider: "fixture".into(),
            model: "pictures".into(),
            revision: None,
        }
    }

    fn recognize<'a>(&'a self, image: DecodedImage, _: &'a CancellationToken) -> OcrFuture<'a> {
        Box::pin(async move {
            let (width, height) = (image.width, image.height);
            assert_eq!(image.pixels.len(), width as usize * height as usize * 3);
            let number = {
                let mut images = self.images.lock().unwrap();
                images.push((width, height));
                images.len()
            };
            if let Some(started) = self.stuck.as_ref().filter(|_| number == 1) {
                started.notify_one();
                std::future::pending::<()>().await;
            }
            let block = |text| OcrBlock {
                text,
                score: None,
                polygon: [OcrPoint { x: 0.0, y: 0.0 }; 4],
            };
            if self.fails == Some(number) {
                return Err(ToolError::UnsupportedResource("engine".into()));
            }
            Ok(vec![
                block(format!("picture {number}")),
                block("end".into()),
            ])
        })
    }
}

fn from(offset: usize) -> PdfReadInput {
    PdfReadInput {
        offset: NonZeroUsize::new(offset).unwrap(),
        ..PdfReadInput::new("report.pdf")
    }
}

async fn read(tool: &PdfReadTool, input: PdfReadInput) -> Result<PdfReadResult, ToolError> {
    let output = tool.read(input, &CancellationToken::new()).await?;
    Ok(output.data)
}

fn sources(result: &PdfReadResult) -> Vec<(usize, PdfTextSource)> {
    let pages = result.pages.iter();
    pages.map(|page| (page.number, page.source)).collect()
}

#[tokio::test]
async fn text_tables_and_document_information_without_a_backend() {
    let tool = PdfReadTool::new(fixtures()).await.unwrap();
    let output = tool.read(from(1), &CancellationToken::new()).await.unwrap();
    let result = output.data;
    assert_eq!((result.path.as_str(), result.page_count), ("report.pdf", 5));
    assert_eq!(
        result.info,
        PdfInfo {
            title: Some("Shipping report".into()),
            author: Some("Dépôt \"Nord\"".into()),
            created: Some("D:20260131120000+01'00'".into()),
            ..PdfInfo::default()
        }
    );
    assert_eq!(
        sources(&result),
        [
            (1, PdfTextSource::Document),
            (2, PdfTextSource::Document),
            (3, PdfTextSource::None),
            (4, PdfTextSource::None),
            (5, PdfTextSource::Document),
        ]
    );
    assert_eq!(
        result.pages[0].text,
        "Shipping report\n\nEvery order left the café on Monday.\nNone was returned."
    );
    assert_eq!(result.pages[1].text, TABLE);
    assert_eq!(result.pages[2].text, "");
    assert_eq!(result.pages[4].text, "Envelope 7F3A");
    assert!(!result.truncated && result.next_offset.is_none() && result.backend.is_none());
    assert_eq!(
        output.text,
        format!(
            "[page 1]\n{}\n\n[page 2]\n{TABLE}\n\n[page 3, no text]\n\n[page 4, no text]\n\n\
             [page 5]\nEnvelope 7F3A\n\n[page_count=5, title=\"Shipping report\", \
             author=\"Dépôt \\\"Nord\\\"\", created=\"D:20260131120000+01'00'\", revision={}]\n",
            result.pages[0].text, result.revision
        )
    );
}

#[tokio::test]
async fn only_pages_without_text_are_recognized_unless_asked() {
    let backend = Arc::new(Backend::default());
    let tool = PdfReadTool::new(fixtures())
        .await
        .unwrap()
        .with_ocr_backend(Arc::<Backend>::clone(&backend))
        .unwrap();
    let result = read(&tool, from(1)).await.unwrap();
    assert_eq!(
        sources(&result),
        [
            (1, PdfTextSource::Document),
            (2, PdfTextSource::Document),
            (3, PdfTextSource::Ocr),
            // Blank: nothing to recognize.
            (4, PdfTextSource::None),
            (5, PdfTextSource::Document),
        ]
    );
    assert_eq!(result.pages[2].text, "picture 1\nend");
    assert_eq!(result.backend.unwrap().model, "pictures");
    // US Letter at 200 pixels per inch.
    assert_eq!(backend.images(), [(1700, 2200)]);

    let stamped = PdfReadInput {
        ocr: true,
        ..from(5)
    };
    let result = read(&tool, stamped).await.unwrap();
    assert_eq!(sources(&result), [(5, PdfTextSource::Ocr)]);
    assert_eq!(result.pages[0].text, "picture 2\nend");
}

#[tokio::test]
async fn calls_stop_at_their_bounds_and_say_where_to_continue() {
    let backend = Arc::new(Backend::default());
    let tool = PdfReadTool::new(fixtures())
        .await
        .unwrap()
        .with_ocr_backend(Arc::<Backend>::clone(&backend))
        .unwrap();
    let limited = |limits| tool.clone().with_limits(limits).unwrap();
    let pages = |result: &PdfReadResult| -> Vec<usize> {
        assert_eq!(result.truncated, result.next_offset.is_some());
        result.pages.iter().map(|page| page.number).collect()
    };

    // The call's page count, then the host's.
    let two = PdfReadInput {
        limit: NonZeroUsize::new(2),
        ..from(1)
    };
    let result = read(&tool, two.clone()).await.unwrap();
    assert_eq!((pages(&result), result.next_offset), (vec![1, 2], Some(3)));
    let one = limited(PdfReadLimits {
        max_pages: 1,
        ..PdfReadLimits::default()
    });
    let result = read(&one, two).await.unwrap();
    assert_eq!((pages(&result), result.next_offset), (vec![1], Some(2)));

    // Text: a page that does not fit is left whole to the next call.
    let first = read(&tool, from(1)).await.unwrap().pages[0].text.len();
    for (max_output_bytes, kept) in [(first + TABLE.len(), 2), (first + TABLE.len() - 1, 1)] {
        let tool = limited(PdfReadLimits {
            max_output_bytes,
            ..PdfReadLimits::default()
        });
        let result = read(&tool, from(1)).await.unwrap();
        assert_eq!(pages(&result).len(), kept);
        assert_eq!(result.next_offset, Some(kept + 1));
        // The recognized page 3 did not fit: no backend gave this text.
        assert!(result.backend.is_none());
    }
    let tiny = limited(PdfReadLimits {
        max_output_bytes: first - 1,
        ..PdfReadLimits::default()
    });
    match read(&tiny, from(1)).await {
        Err(ToolError::LimitExceeded(what)) => assert!(what.contains("page 1"), "{what}"),
        other => panic!("{other:?}"),
    }

    // Recognitions: pages that need none are still read.
    let tool = limited(PdfReadLimits {
        max_ocr_pages: 1,
        ..PdfReadLimits::default()
    });
    let all = |offset| PdfReadInput {
        ocr: true,
        ..from(offset)
    };
    let result = read(&tool, all(1)).await.unwrap();
    assert_eq!((pages(&result), result.next_offset), (vec![1], Some(2)));
    let result = read(&tool, all(5)).await.unwrap();
    assert_eq!((pages(&result), result.next_offset), (vec![5], None));
    let result = read(&tool, from(1)).await.unwrap();
    assert_eq!(pages(&result), [1, 2, 3, 4, 5]);
}

#[tokio::test]
async fn large_pages_are_rendered_within_the_pixel_bound() {
    let root = tempfile::tempdir().unwrap();
    let mut document = Document::empty().unwrap();
    let scan = std::fs::read(fixtures().join("../../../../tests/fixtures/ocr/page.png"));
    let Ok(scan) = scan else {
        return; // A published crate has no repository around it.
    };
    for (width, height) in [(2384.0, 3370.0), (14_400.0, 100.0), (3.0, 3.0)] {
        let page = document.add_page(width, height).unwrap();
        let area = Rect::from_corners(0.0, 0.0, width, height);
        insert_image(&mut document, page, area, &scan, false).unwrap();
    }
    save(&document, &root.path().join("report.pdf"));
    let backend = Arc::new(Backend::default());
    let tool = PdfReadTool::new(root.path())
        .await
        .unwrap()
        .with_ocr_backend(Arc::<Backend>::clone(&backend))
        .unwrap();
    let max_pixels = PdfReadLimits::default().max_render_pixels;
    let result = read(&tool, from(1)).await.unwrap();
    assert_eq!(result.pages.len(), 3);
    let images = backend.images();
    for (width, height) in &images {
        assert!(*width as usize * *height as usize <= max_pixels);
        assert!(*width.max(height) <= 8192);
    }
    // The bounds are used, not only respected.
    assert!(images[0].0 as usize * images[0].1 as usize > max_pixels * 99 / 100);
    assert!(images[1].0 > 8000);
    assert_eq!(images[2], (9, 9));
}

#[tokio::test]
async fn an_image_too_large_to_decode_fails_only_a_page_that_needs_it() {
    let limits = PdfReadLimits {
        // The scans have 1400 x 400 pixels.
        max_image_pixels: 1400 * 400 - 1,
        ..PdfReadLimits::default()
    };
    let tool = PdfReadTool::new(fixtures())
        .await
        .unwrap()
        .with_limits(limits)
        .unwrap()
        .with_ocr_backend(Arc::new(Backend::default()))
        .unwrap();
    // The pages before it are not lost, and the next call says what failed.
    let result = read(&tool, from(1)).await.unwrap();
    assert_eq!((result.pages.len(), result.next_offset), (2, Some(3)));
    match read(&tool, from(3)).await {
        Err(ToolError::LimitExceeded(what)) => {
            assert_eq!(what, "page 3: limit exceeded: max_image_pixels");
        }
        other => panic!("{other:?}"),
    }
    // The stamped scan has text of its own.
    let result = read(&tool, from(4)).await.unwrap();
    assert_eq!(result.pages[1].text, "Envelope 7F3A");
}

#[tokio::test]
async fn a_failed_recognition_keeps_the_pages_read_before_it() {
    let backend = Backend {
        fails: Some(2),
        ..Backend::default()
    };
    let tool = PdfReadTool::new(fixtures())
        .await
        .unwrap()
        .with_ocr_backend(Arc::new(backend))
        .unwrap();
    let all = |offset| PdfReadInput {
        ocr: true,
        ..from(offset)
    };
    let result = read(&tool, all(1)).await.unwrap();
    assert_eq!(sources(&result), [(1, PdfTextSource::Ocr)]);
    assert_eq!(result.next_offset, Some(2));
    // Its third picture is recognized again.
    assert_eq!(read(&tool, all(2)).await.unwrap().pages.len(), 4);

    let backend = Backend {
        fails: Some(1),
        ..Backend::default()
    };
    let tool = tool.with_ocr_backend(Arc::new(backend)).unwrap();
    let error = read(&tool, all(2)).await.unwrap_err();
    assert!(unsupported(&error) && error.to_string().ends_with("engine"));
}

#[tokio::test]
async fn refusals_are_typed_and_name_no_host_path() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::copy(
        fixtures().join("report.pdf"),
        root.path().join("report.pdf"),
    )
    .unwrap();
    std::fs::copy(fixtures().join("report.pdf"), outside.path().join("o.pdf")).unwrap();
    std::fs::write(root.path().join("notes.txt"), "not a PDF").unwrap();
    let mut document = Document::empty().unwrap();
    document.add_page(612.0, 792.0).unwrap();
    for (name, user_password) in [("locked.pdf", "secret"), ("owned.pdf", "")] {
        let encrypt = Encrypt {
            cipher: Cipher::Aes256,
            owner_password: "owner".into(),
            user_password: user_password.into(),
            permissions: 0,
            seed: [7; 32],
        };
        let bytes = document.save(&SaveOptions::default().encrypt(encrypt));
        std::fs::write(root.path().join(name), bytes.unwrap()).unwrap();
    }
    let tool = PdfReadTool::new(root.path()).await.unwrap();
    let max_timeout_ms = PdfReadLimits::default().max_timeout_ms as u64;
    let outside = outside.path().join("o.pdf");
    let cases: [(PdfReadInput, Check, &str); 9] = [
        (PdfReadInput::new("missing.pdf"), invalid, "missing.pdf"),
        (PdfReadInput::new(""), invalid, "empty"),
        (PdfReadInput::new("../o.pdf"), refused, ""),
        (PdfReadInput::new(outside.to_str().unwrap()), refused, ""),
        (PdfReadInput::new("."), unsupported, "regular files"),
        (PdfReadInput::new("notes.txt"), unsupported, "malformed"),
        (PdfReadInput::new("locked.pdf"), unsupported, "password"),
        (from(6), invalid, "which has 5 pages"),
        (
            PdfReadInput {
                timeout_ms: NonZeroU64::new(max_timeout_ms + 1),
                ..from(1)
            },
            invalid,
            "host maximum",
        ),
    ];
    for (input, expected, words) in cases {
        let error = read(&tool, input.clone()).await.unwrap_err();
        let message = error.to_string();
        assert!(expected(&error), "{input:?}: {error:?}");
        assert!(message.contains(words), "{input:?}: {message}");
        assert!(!message.contains(root.path().to_str().unwrap()));
    }
    let recognize = PdfReadInput {
        ocr: true,
        ..from(1)
    };
    let error = read(&tool, recognize).await.unwrap_err();
    assert!(invalid(&error) && error.to_string().contains("OCR backend"));
    // An owner's password alone does not stop a reader.
    let result = read(&tool, PdfReadInput::new("owned.pdf")).await.unwrap();
    assert_eq!(result.page_count, 1);

    let limits = PdfReadLimits::default();
    let small = tool.clone().with_limits(PdfReadLimits {
        max_file_bytes: 10,
        ..limits
    });
    assert!(matches!(
        read(&small.unwrap(), from(1)).await,
        Err(ToolError::LimitExceeded(_))
    ));
    for limits in [
        PdfReadLimits {
            max_pages: 0,
            ..limits
        },
        PdfReadLimits {
            default_timeout_ms: limits.max_timeout_ms + 1,
            ..limits
        },
    ] {
        assert!(tool.clone().with_limits(limits).is_err());
    }
    assert!(
        PdfReadTool::new(root.path().join("notes.txt"))
            .await
            .is_err()
    );
}

type Check = fn(&ToolError) -> bool;

fn invalid(error: &ToolError) -> bool {
    matches!(error, ToolError::InvalidInput(_))
}
fn refused(error: &ToolError) -> bool {
    matches!(error, ToolError::AccessRefused(_))
}
fn unsupported(error: &ToolError) -> bool {
    matches!(error, ToolError::UnsupportedResource(_))
}

#[tokio::test]
async fn cancellation_and_the_deadline_end_a_recognition_and_free_its_slot() {
    for cancelled in [true, false] {
        let started = Arc::new(tokio::sync::Notify::new());
        let backend = Backend {
            stuck: Some(Arc::clone(&started)),
            ..Backend::default()
        };
        let tool = PdfReadTool::new(fixtures())
            .await
            .unwrap()
            .with_ocr_backend(Arc::new(backend))
            .unwrap();
        let cancel = CancellationToken::new();
        let input = PdfReadInput {
            timeout_ms: NonZeroU64::new(if cancelled { 60_000 } else { 1_000 }),
            ..from(3)
        };
        let stop = async {
            // The deadline also ends a call that did not reach the backend.
            if cancelled {
                started.notified().await;
                cancel.cancel();
            }
        };
        match tokio::join!(tool.read(input, &cancel), stop).0 {
            Err(ToolError::Cancelled) => assert!(cancelled),
            Err(ToolError::LimitExceeded(what)) => {
                assert!(!cancelled);
                assert_eq!(what, "pdf_read deadline exceeded");
            }
            other => panic!("{other:?}"),
        }
        // Both slots are free again.
        let text = || PdfReadInput {
            limit: NonZeroUsize::new(2),
            ..from(1)
        };
        let (first, second) = tokio::join!(read(&tool, text()), read(&tool, text()));
        assert!(first.is_ok() && second.is_ok());
    }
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
        std::fs::copy(fixtures().join("report.pdf"), directory.join("report.pdf")).unwrap();
    }
    std::os::unix::fs::symlink(&private, project.join("link")).unwrap();
    let tool = PdfReadTool::new(&project).await.unwrap();
    let roots = [&extra, &shared].map(|root| (root.clone(), root.clone()));
    let scoped = tool.scoped(&roots, std::slice::from_ref(&private));
    let spelled = |path: &Path| path.to_str().unwrap().to_owned();
    let [added, granted, secret] =
        [&extra, &shared, &private].map(|root| spelled(&root.join("report.pdf")));
    for path in ["report.pdf", &added, &granted] {
        let result = read(&scoped, PdfReadInput::new(path)).await.unwrap();
        assert_eq!((result.path.as_str(), result.page_count), (path, 5));
    }
    for path in [
        "private/report.pdf",
        "private/missing",
        "link/report.pdf",
        &secret,
    ] {
        let result = read(&scoped, PdfReadInput::new(path)).await;
        assert!(result.as_ref().is_err_and(refused), "{path}: {result:?}");
    }
    // The tool it comes from keeps its own scope.
    assert!(read(&tool, PdfReadInput::new(&secret)).await.is_ok());
    assert!(read(&tool, PdfReadInput::new(&added)).await.is_err());
}
