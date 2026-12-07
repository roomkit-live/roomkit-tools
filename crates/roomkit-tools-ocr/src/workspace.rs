use std::num::NonZeroU64;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use roomkit_tools_core::{Output, ToolError};
use roomkit_tools_image::{DecodedImage, ImageWorkspace, ViewImageLimits, decode_rgb};
use sha2::{Digest, Sha256};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{OcrBlock, OcrIdentity, OcrInput, OcrLimits, OcrResult};

/// The `ocr` tool without its backend: what [`crate::OcrTool`] and the Python
/// binding, whose backends are Python objects, do around a recognition.
/// Clones share one slot, held from the decoding to the result.
#[derive(Clone, Debug)]
pub struct OcrWorkspace {
    images: ImageWorkspace,
    limits: OcrLimits,
    slot: Arc<Semaphore>,
}

impl OcrWorkspace {
    /// Resolve the root of the images a backend of this identity reads.
    ///
    /// # Errors
    /// Rejects empty or oversized identity fields and an inaccessible root.
    pub async fn new(root: impl AsRef<Path>, identity: &OcrIdentity) -> Result<Self, ToolError> {
        if identity.provider.is_empty()
            || identity.provider.len() > 128
            || identity.model.is_empty()
            || identity.model.len() > 256
            || identity.revision.as_ref().is_some_and(|s| s.len() > 256)
        {
            return Err(ToolError::InvalidInput(
                "invalid OCR backend identity".into(),
            ));
        }
        Ok(Self {
            images: ImageWorkspace::new(root).await?,
            limits: OcrLimits::default(),
            slot: Arc::new(Semaphore::new(1)),
        })
    }

    /// Set host bounds.
    ///
    /// # Errors
    /// Rejects zero, inconsistent or unrepresentable bounds.
    pub fn with_limits(mut self, limits: OcrLimits) -> Result<Self, ToolError> {
        if [
            limits.max_file_bytes,
            limits.max_dimension,
            limits.max_pixels,
            limits.max_decode_bytes,
            limits.max_output_bytes,
            limits.max_blocks,
            limits.default_timeout_ms,
            limits.max_timeout_ms,
        ]
        .contains(&0)
            || limits.max_file_bytes == usize::MAX
            || limits.max_dimension > u32::MAX as usize
            || limits.default_timeout_ms > limits.max_timeout_ms
            || limits.max_timeout_ms > 86_400_000
        {
            return Err(ToolError::InvalidInput(
                "invalid OCR resource limits".into(),
            ));
        }
        self.limits = limits;
        Ok(self)
    }

    /// Check a call's arguments and give its deadline, which covers the slot,
    /// the image and the recognition.
    ///
    /// # Errors
    /// Rejects an invalid rotation, revision or timeout.
    pub fn timeout(&self, input: &OcrInput) -> Result<Duration, ToolError> {
        if !matches!(input.rotation_degrees, 0 | 90 | 180 | 270) {
            return Err(ToolError::InvalidInput(
                "rotation_degrees must be 0, 90, 180 or 270".into(),
            ));
        }
        if let Some(revision) = &input.expected_revision
            && !revision.strip_prefix("sha256:").is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        {
            return Err(ToolError::InvalidInput(
                "expected_revision must be a lowercase sha256 digest".into(),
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

    /// Wait for the slot, then read and decode the image to recognize. The
    /// slot is released with the page, or when an abandoned decoding ends.
    ///
    /// # Errors
    /// Returns path, revision, decode and limit errors.
    pub async fn load(&self, input: OcrInput) -> Result<(OcrPage, DecodedImage), ToolError> {
        let slot = Arc::clone(&self.slot)
            .acquire_owned()
            .await
            .map_err(|_| ToolError::Cancelled)?;
        let (path, bytes) = self
            .images
            .load(&input.path, self.limits.max_file_bytes)
            .await?;
        let path = self.images.relative(&path)?;
        let limits = self.limits;
        tokio::task::spawn_blocking(move || {
            let revision = roomkit_tools_core::revision::sha256(&Sha256::digest(&bytes));
            if input
                .expected_revision
                .is_some_and(|expected| expected != revision)
            {
                return Err(ToolError::AccessRefused(
                    "image changed since expected_revision".into(),
                ));
            }
            let bounds = ViewImageLimits {
                max_dimension: limits.max_dimension,
                max_pixels: limits.max_pixels,
                max_decode_bytes: limits.max_decode_bytes,
                ..ViewImageLimits::default()
            };
            let image = decode_rgb(&bytes, &bounds, input.rotation_degrees)?;
            let page = OcrPage {
                path,
                revision,
                original_width: image.original_width,
                original_height: image.original_height,
                width: image.width,
                height: image.height,
                orientation_applied: image.orientation_applied,
                rotation_degrees: input.rotation_degrees,
                limits,
                _slot: slot,
            };
            Ok((page, image))
        })
        .await
        .map_err(|_| ToolError::UnsupportedResource("OCR image worker failed".into()))?
    }
}

/// An image under recognition, which holds its workspace's slot.
#[derive(Debug)]
pub struct OcrPage {
    path: String,
    revision: String,
    original_width: u32,
    original_height: u32,
    width: u32,
    height: u32,
    orientation_applied: bool,
    rotation_degrees: u16,
    limits: OcrLimits,
    _slot: OwnedSemaphorePermit,
}

impl OcrPage {
    /// Keep whole blocks in reading order while the returned text, each block's
    /// text once and a newline between blocks, fits `max_output_bytes` and the
    /// count fits `max_blocks`. Only the text counts: `data.text` and the rendered
    /// `text` repeat it, and `max_blocks` bounds the geometry, so counting those
    /// spent most of the budget on copies.
    ///
    /// # Errors
    /// Refuses scores and corners a backend must not return.
    pub fn output(
        self,
        backend: OcrIdentity,
        blocks: Vec<OcrBlock>,
    ) -> Result<Output<OcrResult>, ToolError> {
        let mut omitted_blocks = blocks.len();
        let mut kept: Vec<OcrBlock> = Vec::new();
        let mut text = String::new();
        for block in blocks {
            if !self.holds(&block) {
                return Err(ToolError::UnsupportedResource(
                    "OCR backend returned invalid geometry or scores".into(),
                ));
            }
            let separator = if kept.is_empty() { "" } else { "\n" };
            if kept.len() >= self.limits.max_blocks
                || text.len() + separator.len() + block.text.len() > self.limits.max_output_bytes
            {
                break;
            }
            text.push_str(separator);
            text.push_str(&block.text);
            kept.push(block);
            omitted_blocks -= 1;
        }
        let truncated = omitted_blocks != 0;
        let rendered = format!(
            "OCR {:?} ({}x{}, rotation={}, truncated={truncated}, omitted_blocks={omitted_blocks}, revision={}):\n{text}",
            self.path, self.width, self.height, self.rotation_degrees, self.revision,
        );
        let result = OcrResult {
            path: self.path,
            revision: self.revision,
            backend,
            original_width: self.original_width,
            original_height: self.original_height,
            width: self.width,
            height: self.height,
            orientation_applied: self.orientation_applied,
            rotation_degrees: self.rotation_degrees,
            text,
            blocks: kept,
            truncated,
            omitted_blocks,
        };
        Ok(Output::new(result, rendered))
    }

    /// A finite score in 0..=1, if any, and corners inside the oriented image.
    fn holds(&self, block: &OcrBlock) -> bool {
        !block
            .score
            .is_some_and(|s| !s.is_finite() || !(0.0..=1.0).contains(&s))
            && block.polygon.iter().all(|p| {
                p.x.is_finite()
                    && p.y.is_finite()
                    && p.x >= 0.0
                    && p.y >= 0.0
                    && f64::from(p.x) <= f64::from(self.width)
                    && f64::from(p.y) <= f64::from(self.height)
            })
    }
}
