use std::num::NonZeroUsize;
use std::time::Instant;

use roomkit_tools_core::{Output, ToolError};
use roomkit_tools_image::DecodedImage;
use roomkit_tools_ocr::{OcrBlock, OcrIdentity};
use sealwax_core::{Document, Error, Limits, OpenOptions};
use sha2::{Digest, Sha256};
use tokio::sync::OwnedSemaphorePermit;
use tokio_util::sync::CancellationToken;

use crate::workspace::{PdfStep, PdfWorkspace, blocking};
use crate::{PdfPage, PdfReadInput, PdfReadResult, PdfTextSource, output, picture, source, text};

/// A call in progress, which holds its slot.
#[derive(Debug)]
pub struct PdfReading {
    document: Document,
    /// The same one under the bounds of a rendering, when the host has an OCR
    /// backend.
    pictures: Option<Document>,
    result: PdfReadResult,
    /// Index of the next page to read, and the end of the call's pages.
    next: usize,
    end: usize,
    /// Bytes of text and recognitions the call may still return and ask.
    text_left: usize,
    ocr_left: usize,
    /// Recognize the pages that have text too.
    all: bool,
    cancel: CancellationToken,
    _slot: OwnedSemaphorePermit,
}

impl PdfReading {
    pub(crate) fn open(
        workspace: &PdfWorkspace,
        input: &PdfReadInput,
        deadline: Instant,
        cancel: CancellationToken,
        slot: OwnedSemaphorePermit,
    ) -> Result<Self, ToolError> {
        let limits = workspace.limits;
        let (path, bytes) = source::load(&workspace.root, &input.path, limits.max_file_bytes)?;
        let revision = roomkit_tools_core::revision::sha256(&Sha256::digest(&bytes));
        let open = |bytes: Vec<u8>, bounds| {
            let options = OpenOptions::default()
                .max_file_bytes(limits.max_file_bytes)
                .limits(bounds);
            Document::open(bytes, &options).map_err(|error| refusal(&error, ""))
        };
        let mut bounds = Limits::default();
        bounds.deadline = Some(deadline);
        let pictures = if workspace.recognizes {
            Some(open(bytes.clone(), picture::bounds(bounds, &limits))?)
        } else {
            None
        };
        let document = open(bytes, bounds)?;
        let page_count = document.page_count();
        let next = input.offset.get() - 1;
        if next >= page_count {
            let pages = if page_count == 1 { "page" } else { "pages" };
            return Err(ToolError::InvalidInput(format!(
                "offset {} is beyond the end of the document, which has {page_count} {pages}",
                input.offset
            )));
        }
        let count = input
            .limit
            .map_or(limits.max_pages, NonZeroUsize::get)
            .min(limits.max_pages);
        Ok(Self {
            result: PdfReadResult {
                path,
                revision,
                page_count,
                info: output::info(&document),
                pages: Vec::new(),
                truncated: false,
                next_offset: None,
                backend: None,
            },
            document,
            pictures,
            next,
            end: next.saturating_add(count).min(page_count),
            text_left: limits.max_output_bytes,
            ocr_left: limits.max_ocr_pages,
            all: input.ocr,
            cancel,
            _slot: slot,
        })
    }

    /// Complete the page under recognition with its blocks, in reading order,
    /// and read on.
    ///
    /// # Errors
    /// Returns document and limit errors.
    pub async fn recognized(
        mut self: Box<Self>,
        backend: OcrIdentity,
        blocks: Vec<OcrBlock>,
    ) -> Result<PdfStep, ToolError> {
        let lines: Vec<String> = blocks.into_iter().map(|block| block.text).collect();
        if self.push(PdfTextSource::Ocr, lines.join("\n"))? {
            self.result.backend = Some(backend);
        }
        blocking(move || self.advance()).await
    }

    /// Read pages up to the next one to recognize, or to the end of the call.
    pub(crate) fn advance(mut self) -> Result<PdfStep, ToolError> {
        let image = self.read_text();
        // Both keep the document for this thread's next call.
        sealwax_text::release_cache();
        sealwax_raster::release_cache();
        match image {
            Ok(Some(image)) => Ok(PdfStep::Recognize(Box::new(self), image)),
            Ok(None) => Ok(PdfStep::Done(Box::new(self.output()))),
            Err(ToolError::Cancelled) => Err(ToolError::Cancelled),
            Err(error) => self.partial().map(PdfStep::Done).ok_or(error),
        }
    }

    /// End the call before a page that failed, so that the pages read are not
    /// lost: the next call starts at that page and reports the failure. `None`
    /// when no page was read.
    pub fn partial(self) -> Option<Box<Output<PdfReadResult>>> {
        (!self.result.pages.is_empty()).then(|| Box::new(self.output()))
    }

    fn read_text(&mut self) -> Result<Option<DecodedImage>, ToolError> {
        while self.next < self.end {
            if self.cancel.is_cancelled() {
                return Err(ToolError::Cancelled);
            }
            if !self.all {
                let text = text::page(&self.document, self.next).map_err(|e| self.failed(&e))?;
                if !text.is_empty() {
                    self.push(PdfTextSource::Document, text)?;
                    continue;
                }
            }
            if let Some(pictures) = &self.pictures {
                let image = picture::render(pictures, self.next, &self.cancel)
                    .map_err(|e| self.failed(&e))?
                    .ok_or(ToolError::Cancelled)?;
                if !picture::blank(&image) {
                    let Some(left) = self.ocr_left.checked_sub(1) else {
                        self.end = self.next;
                        break;
                    };
                    self.ocr_left = left;
                    return Ok(Some(image));
                }
            }
            self.push(PdfTextSource::None, String::new())?;
        }
        Ok(None)
    }

    /// Add the next page, or end the call before it when its text does not fit.
    fn push(&mut self, source: PdfTextSource, text: String) -> Result<bool, ToolError> {
        let number = self.next + 1;
        let Some(left) = self.text_left.checked_sub(text.len()) else {
            if self.result.pages.is_empty() {
                return Err(ToolError::LimitExceeded(format!(
                    "the text of page {number} exceeds max_output_bytes"
                )));
            }
            self.end = self.next;
            return Ok(false);
        };
        self.text_left = left;
        self.next = number;
        self.result.pages.push(PdfPage {
            number,
            source,
            text,
        });
        Ok(true)
    }

    /// A failure on the next page, named so that a caller can read around it.
    fn failed(&self, error: &Error) -> ToolError {
        refusal(error, &format!("page {}: ", self.next + 1))
    }

    fn output(mut self) -> Output<PdfReadResult> {
        self.result.next_offset = (self.next < self.result.page_count).then_some(self.next + 1);
        self.result.truncated = self.result.next_offset.is_some();
        let text = output::rendered(&self.result);
        Output::new(self.result, text)
    }
}

/// An error of the document, whose words never quote its content. `page` says
/// which page failed, if one did.
fn refusal(error: &Error, page: &str) -> ToolError {
    if matches!(error, Error::Timeout) {
        ToolError::LimitExceeded("pdf_read deadline exceeded".into())
    } else if matches!(error, Error::LimitExceeded { .. }) {
        ToolError::LimitExceeded(format!("{page}{error}"))
    } else {
        ToolError::UnsupportedResource(format!("{page}{error}"))
    }
}
