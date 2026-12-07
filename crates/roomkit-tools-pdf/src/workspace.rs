use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use roomkit_tools_core::{Output, ToolError, WorkspaceRoot};
use roomkit_tools_image::DecodedImage;
use roomkit_tools_ocr::OcrIdentity;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::reading::PdfReading;
use crate::{PdfReadInput, PdfReadLimits, PdfReadResult, source};

/// The `pdf_read` tool without its OCR backend: what [`crate::PdfReadTool`]
/// and the Python binding, whose backends are Python objects, do around the
/// recognitions. Clones share two slots, each held by a call until its result.
#[derive(Clone, Debug)]
pub struct PdfWorkspace {
    pub(crate) root: WorkspaceRoot,
    pub(crate) limits: PdfReadLimits,
    pub(crate) recognizes: bool,
    slots: Arc<Semaphore>,
}

/// What a call needs next.
#[derive(Debug)]
pub enum PdfStep {
    /// Recognize this picture of a page, then pass its blocks to the reading.
    Recognize(Box<PdfReading>, DecodedImage),
    /// Nothing: the call is complete.
    Done(Box<Output<PdfReadResult>>),
}

impl PdfWorkspace {
    /// Resolve the root of the documents.
    ///
    /// # Errors
    /// Returns I/O errors for an inaccessible root and invalid input for a file.
    pub async fn new(root: impl AsRef<Path>) -> Result<Self, ToolError> {
        let given: PathBuf = root.as_ref().into();
        Ok(Self {
            root: blocking(move || source::root(&given)).await?,
            limits: PdfReadLimits::default(),
            recognizes: false,
            slots: Arc::new(Semaphore::new(2)),
        })
    }

    /// The same workspace, its slots shared, with another path scope; see [`crate::PdfReadTool::scoped`].
    #[must_use]
    pub fn scoped(&self, roots: &[(PathBuf, PathBuf)], excluded: &[PathBuf]) -> Self {
        let mut next = self.clone();
        next.root = self.root.scoped(roots, excluded);
        next
    }

    /// Ask for the recognition of pages, by a backend of this identity.
    ///
    /// # Errors
    /// Rejects empty or oversized identity fields.
    pub fn with_ocr_backend(mut self, identity: &OcrIdentity) -> Result<Self, ToolError> {
        identity.validate()?;
        self.recognizes = true;
        Ok(self)
    }

    /// Set host bounds.
    ///
    /// # Errors
    /// Rejects zero, inconsistent or unrepresentable bounds.
    pub fn with_limits(mut self, limits: PdfReadLimits) -> Result<Self, ToolError> {
        if [
            limits.max_file_bytes,
            limits.max_pages,
            limits.max_output_bytes,
            limits.max_ocr_pages,
            limits.max_render_pixels,
            limits.max_image_pixels,
            limits.default_timeout_ms,
            limits.max_timeout_ms,
        ]
        .contains(&0)
            || limits.max_file_bytes == usize::MAX
            || limits.default_timeout_ms > limits.max_timeout_ms
            || limits.max_timeout_ms > 86_400_000
        {
            return Err(ToolError::InvalidInput(
                "invalid pdf_read resource limits".into(),
            ));
        }
        self.limits = limits;
        Ok(self)
    }

    /// Check a call's arguments and give its deadline, which covers the slot,
    /// the document and the recognitions.
    ///
    /// # Errors
    /// Rejects a timeout over the maximum, and `ocr` without a backend.
    pub fn timeout(&self, input: &PdfReadInput) -> Result<Duration, ToolError> {
        if input.ocr && !self.recognizes {
            return Err(ToolError::InvalidInput(
                "ocr needs an OCR backend, and the host has none".into(),
            ));
        }
        let timeout = input
            .timeout_ms
            .map_or(self.limits.default_timeout_ms as u64, NonZeroU64::get);
        let max = self.limits.max_timeout_ms as u64;
        if timeout > max {
            return Err(ToolError::InvalidInput(format!(
                "timeout_ms exceeds the host maximum of {max} ms"
            )));
        }
        Ok(Duration::from_millis(timeout))
    }

    /// Wait for a slot, then read pages up to the first one to recognize, or
    /// to the end of the call. Work already started stops at the next page
    /// once `cancel` is cancelled, and keeps its slot until then.
    ///
    /// # Errors
    /// Returns argument, path, document and limit errors.
    pub async fn read(
        &self,
        input: PdfReadInput,
        cancel: CancellationToken,
    ) -> Result<PdfStep, ToolError> {
        let deadline = Instant::now() + self.timeout(&input)?;
        let slot = Arc::clone(&self.slots)
            .acquire_owned()
            .await
            .map_err(|_| ToolError::Cancelled)?;
        let workspace = self.clone();
        blocking(move || PdfReading::open(&workspace, &input, deadline, cancel, slot)?.advance())
            .await
    }
}

/// Run blocking work, whose panic is an error of the call.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, ToolError> + Send + 'static,
) -> Result<T, ToolError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ToolError::UnsupportedResource("PDF worker failed".into()))?
}
