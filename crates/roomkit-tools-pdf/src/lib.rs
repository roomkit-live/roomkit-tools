//! The `pdf_read` tool: the text and document information of a local PDF,
//! page by page, built on [sealwax](https://github.com/sealwax/sealwax).
//!
//! Pages without text, such as scans, are recognized when the host supplies an
//! [`OcrBackend`]. Documents are untrusted input: bounds on their size, drawing
//! cost and decompression hold before a page is interpreted, but they are no
//! process-wide memory quota. Paths assume a host-controlled tree.

#![forbid(unsafe_code)]

mod output;
mod picture;
mod reading;
mod source;
mod text;
mod types;
mod workspace;
#[doc(hidden)]
pub use reading::PdfReading;
pub use types::{PdfInfo, PdfPage, PdfReadInput, PdfReadLimits, PdfReadResult, PdfTextSource};
#[doc(hidden)]
pub use workspace::{PdfStep, PdfWorkspace};

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use roomkit_tools_core::{Definition, Output, ToolError};
use roomkit_tools_ocr::OcrBackend;
use tokio_util::sync::CancellationToken;

/// Individually selectable PDF reading under an explicit workspace and limits.
/// Clones run two calls at a time.
#[derive(Clone, Debug)]
pub struct PdfReadTool {
    workspace: PdfWorkspace,
    ocr_backend: Option<Arc<dyn OcrBackend>>,
}

impl PdfReadTool {
    /// Resolve a workspace. Pages without text are returned empty until the
    /// host selects a backend ([`PdfReadTool::with_ocr_backend`]).
    ///
    /// # Errors
    /// Returns I/O errors for an inaccessible root and invalid input for a file.
    pub async fn new(root: impl AsRef<Path>) -> Result<Self, ToolError> {
        Ok(Self {
            workspace: PdfWorkspace::new(root).await?,
            ocr_backend: None,
        })
    }

    /// Use a host-authorized path scope, keeping the limits and sharing the slots.
    /// Each entry pairs a host-canonicalized absolute directory with its accepted
    /// spelling. Excluded absolute directories are private at or below each root.
    #[must_use]
    pub fn scoped(&self, roots: &[(PathBuf, PathBuf)], excluded: &[PathBuf]) -> Self {
        let mut next = self.clone();
        next.workspace = self.workspace.scoped(roots, excluded);
        next
    }

    /// Recognize the pages without text, rendered as pictures, with this
    /// backend, which may be shared with other tools.
    ///
    /// # Errors
    /// Rejects a backend whose identity has empty or oversized fields.
    pub fn with_ocr_backend(mut self, ocr_backend: Arc<dyn OcrBackend>) -> Result<Self, ToolError> {
        self.workspace = self.workspace.with_ocr_backend(&ocr_backend.identity())?;
        self.ocr_backend = Some(ocr_backend);
        Ok(self)
    }

    /// Set host bounds.
    ///
    /// # Errors
    /// Rejects zero, inconsistent or unrepresentable bounds.
    pub fn with_limits(mut self, limits: PdfReadLimits) -> Result<Self, ToolError> {
        self.workspace = self.workspace.with_limits(limits)?;
        Ok(self)
    }

    /// Schemas derived from the actual Rust input and output types.
    pub fn definition() -> Definition {
        Definition::new::<PdfReadInput, PdfReadResult>(
            "pdf_read",
            "Read a local PDF: its text page by page, page count, title, author and dates. Returns next_offset while pages remain. Pages without text, such as scans, are recognized if the host has OCR, possibly with errors, and marked ocr; otherwise they come back marked no text. If a scan has only a stamp or wrong text, retry with ocr=true. Password-protected files are refused.",
        )
    }

    /// Read the requested pages. The deadline includes queueing and recognition.
    ///
    /// # Errors
    /// Returns argument, path, document, backend, limit or cancellation errors.
    /// An offset beyond the last page is invalid. A page that fails after others
    /// were read ends the call before it: the next call reports the failure.
    pub async fn read(
        &self,
        input: PdfReadInput,
        cancel: &CancellationToken,
    ) -> Result<Output<PdfReadResult>, ToolError> {
        let timeout = self.workspace.timeout(&input)?;
        let token = cancel.child_token();
        let _guard = token.clone().drop_guard();
        tokio::select! {
            biased;
            () = token.cancelled() => Err(ToolError::Cancelled),
            result = tokio::time::timeout(timeout, self.run(input, &token)) =>
                result.map_err(|_| ToolError::LimitExceeded("pdf_read deadline exceeded".into()))?,
        }
    }

    async fn run(
        &self,
        input: PdfReadInput,
        token: &CancellationToken,
    ) -> Result<Output<PdfReadResult>, ToolError> {
        let mut step = self.workspace.read(input, token.clone()).await?;
        loop {
            step = match (step, &self.ocr_backend) {
                (PdfStep::Done(output), _) => return Ok(*output),
                (PdfStep::Recognize(reading, image), Some(backend)) => {
                    match backend.recognize(image, token).await {
                        Ok(blocks) => reading.recognized(backend.identity(), blocks).await?,
                        Err(ToolError::Cancelled) => return Err(ToolError::Cancelled),
                        Err(error) => PdfStep::Done(reading.partial().ok_or(error)?),
                    }
                }
                // Only a workspace given a backend asks for a recognition.
                (PdfStep::Recognize(..), None) => {
                    return Err(ToolError::InvalidInput("no OCR backend".into()));
                }
            }
        }
    }
}

// The README's example is compiled and run as a doctest.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
