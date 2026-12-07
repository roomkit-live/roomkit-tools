//! The `ocr` tool and its contract, independent of recognition engines.
//!
//! The tool reads, decodes and bounds; an [`OcrBackend`] only recognizes a
//! decoded image. Share one backend across tools to reuse its models. Inputs
//! assume a host-controlled tree.

#![forbid(unsafe_code)]

mod types;
mod workspace;
pub use types::{OcrBlock, OcrIdentity, OcrInput, OcrLimits, OcrPoint, OcrResult};
#[doc(hidden)]
pub use workspace::{OcrPage, OcrWorkspace};

use std::{
    fmt::Debug,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

use roomkit_tools_core::{Definition, Output, ToolError};
pub use roomkit_tools_image::DecodedImage;
use tokio_util::sync::CancellationToken;

/// The blocks of one image, in reading order.
pub type OcrFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<OcrBlock>, ToolError>> + Send + 'a>>;

/// A host-selected recognition engine, which owns its models and its workers.
/// Implementations run blocking work on their own workers, return finite
/// coordinates in the supplied oriented image, and must not silently rotate it
/// or contact a service the host did not configure.
pub trait OcrBackend: Debug + Send + Sync {
    /// Stable host-selected identity for result provenance. Read again after a
    /// recognition, which may have loaded the models.
    fn identity(&self) -> OcrIdentity;
    /// Recognize complete blocks in reading order. The tool drops the future on
    /// cancellation and at the deadline, and cancels the token.
    ///
    /// # Errors
    /// Returns backend configuration, recognition or cancellation errors.
    fn recognize<'a>(&'a self, image: DecodedImage, cancel: &'a CancellationToken)
    -> OcrFuture<'a>;
}

/// Individually selectable OCR under an explicit workspace and limits.
/// Clones run one call at a time.
#[derive(Clone, Debug)]
pub struct OcrTool {
    workspace: OcrWorkspace,
    backend: Arc<dyn OcrBackend>,
}

impl OcrTool {
    /// Resolve a workspace and bind the host's recognition backend.
    ///
    /// # Errors
    /// Returns an error if the workspace is not an accessible directory, or if
    /// the backend's identity has empty or oversized fields.
    pub async fn new(
        root: impl AsRef<Path>,
        backend: Arc<dyn OcrBackend>,
    ) -> Result<Self, ToolError> {
        Ok(Self {
            workspace: OcrWorkspace::new(root, &backend.identity()).await?,
            backend,
        })
    }

    /// Use a host-authorized path scope, keeping the limits and sharing the slot.
    /// Each entry pairs a host-canonicalized absolute directory with its accepted
    /// spelling. Excluded absolute directories are private at or below each root.
    #[must_use]
    pub fn scoped(&self, roots: &[(PathBuf, PathBuf)], excluded: &[PathBuf]) -> Self {
        let mut next = self.clone();
        next.workspace = self.workspace.scoped(roots, excluded);
        next
    }

    /// Set host bounds. These do not constitute a process-wide native heap quota.
    ///
    /// # Errors
    /// Rejects zero, inconsistent or unrepresentable bounds.
    pub fn with_limits(mut self, limits: OcrLimits) -> Result<Self, ToolError> {
        self.workspace = self.workspace.with_limits(limits)?;
        Ok(self)
    }

    /// Schemas derived from the actual Rust input and output types.
    pub fn definition() -> Definition {
        Definition::new::<OcrInput, OcrResult>(
            "ocr",
            "Extract positioned text blocks from a local PNG, JPEG or static WebP image. Recognition can be wrong whatever the score. Coordinates are after EXIF and rotation_degrees; there is no automatic orientation. Check truncated and omitted_blocks. No PDFs or diagram interpretation.",
        )
    }

    /// Transcribe an image. Deadline includes queueing, loading and recognition.
    ///
    /// # Errors
    /// Returns input, path, revision, decode, backend, limit or cancellation errors.
    pub async fn ocr(
        &self,
        input: OcrInput,
        cancel: &CancellationToken,
    ) -> Result<Output<OcrResult>, ToolError> {
        let timeout = self.workspace.timeout(&input)?;
        let token = cancel.child_token();
        let _guard = token.clone().drop_guard();
        let call = async {
            let (page, image) = self.workspace.load(input).await?;
            let blocks = self.backend.recognize(image, &token).await?;
            page.output(self.backend.identity(), blocks)
        };
        tokio::select! {
            biased;
            () = token.cancelled() => Err(ToolError::Cancelled),
            result = tokio::time::timeout(timeout, call) =>
                result.map_err(|_| ToolError::LimitExceeded("ocr deadline exceeded".into()))?,
        }
    }
}

// The README's example is compiled and run as a doctest.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
