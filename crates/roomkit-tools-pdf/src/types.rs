use std::num::{NonZeroU64, NonZeroUsize};

use roomkit_tools_ocr::OcrIdentity;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The pages of a PDF to read.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PdfReadInput {
    /// PDF file in the workspace.
    pub path: String,
    /// First page to return.
    #[serde(default = "first_page")]
    pub offset: NonZeroUsize,
    /// Page count, capped by the host.
    #[serde(default)]
    pub limit: Option<NonZeroUsize>,
    /// Recognize the pages as pictures even where they have text: for a scan
    /// whose text is partial or wrong. Needs an OCR backend on the host.
    #[serde(default)]
    pub ocr: bool,
    /// Deadline in ms; one above the host maximum is refused.
    pub timeout_ms: Option<NonZeroU64>,
}

impl PdfReadInput {
    /// Read `path` from its first page, with the host's default page count and
    /// timeout, as Python's `read(path)`.
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            offset: first_page(),
            limit: None,
            ocr: false,
            timeout_ms: None,
        }
    }
}

const fn first_page() -> NonZeroUsize {
    NonZeroUsize::MIN
}

/// Host resource bounds of one call.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PdfReadLimits {
    /// Bytes of the PDF file, which is read whole.
    pub max_file_bytes: usize,
    /// Pages returned by one call.
    pub max_pages: usize,
    /// Bytes of page text returned by one call. A page that does not fit is
    /// left to the next call; one that fits in no call fails. The envelope
    /// holds that text twice, in `pages` and rendered.
    pub max_output_bytes: usize,
    /// Pages recognized by one call; the next ones are left to the next call.
    pub max_ocr_pages: usize,
    /// Pixels of a page rendered for recognition: at 200 pixels per inch, or
    /// less for a page too large for that.
    pub max_render_pixels: usize,
    /// Pixels of an image decoded to render its page; a page with a larger one
    /// fails when it needs recognition. An A3 scan at 600 per inch has 70
    /// million.
    pub max_image_pixels: usize,
    /// Default deadline, including queueing and recognition.
    pub default_timeout_ms: usize,
    /// Maximum allowed deadline.
    pub max_timeout_ms: usize,
}

impl Default for PdfReadLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 64 * 1024 * 1024,
            max_pages: 20,
            max_output_bytes: 50 * 1024,
            max_ocr_pages: 4,
            max_render_pixels: 16_000_000,
            max_image_pixels: 80_000_000,
            default_timeout_ms: 60_000,
            max_timeout_ms: 300_000,
        }
    }
}

/// What the document says about itself: never checked, often absent or stale.
/// Each value is cut at 1 KiB.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub struct PdfInfo {
    /// Title.
    pub title: Option<String>,
    /// Author.
    pub author: Option<String>,
    /// Subject.
    pub subject: Option<String>,
    /// Keywords, as one string.
    pub keywords: Option<String>,
    /// Application the document was written with.
    pub creator: Option<String>,
    /// Software that made the PDF.
    pub producer: Option<String>,
    /// Creation date as written, for example `D:20260131120000+01'00'`.
    pub created: Option<String>,
    /// Date of the last change, as written.
    pub modified: Option<String>,
}

/// Where a page's text comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PdfTextSource {
    /// The document's own text, a scan's invisible text layer included.
    Document,
    /// Recognized by the host's OCR backend, possibly with errors.
    Ocr,
    /// No text: a blank page, or a picture when the host has no OCR backend.
    None,
}

/// One page's text.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub struct PdfPage {
    /// Position in the document, from 1; the number printed on it can differ.
    pub number: usize,
    /// Where the text comes from.
    pub source: PdfTextSource,
    /// Lines in the document's order, blocks separated by an empty line and
    /// the cells of a row by tabs.
    pub text: String,
}

/// Pages of a PDF and the information needed to continue reading it.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub struct PdfReadResult {
    /// Workspace-relative path of the file read, usable by the other tools.
    pub path: String,
    /// SHA-256 revision of the file.
    pub revision: String,
    /// Pages in the document.
    pub page_count: usize,
    /// What the document says about itself.
    pub info: PdfInfo,
    /// Complete pages, in order.
    pub pages: Vec<PdfPage>,
    /// Whether more pages remain after these.
    pub truncated: bool,
    /// First page to read next, or `None` at the end.
    pub next_offset: Option<usize>,
    /// Backend that recognized the `ocr` pages, if any.
    pub backend: Option<OcrIdentity>,
}
