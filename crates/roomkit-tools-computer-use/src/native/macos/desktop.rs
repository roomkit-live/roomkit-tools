//! Host-only main-display snapshots. Requires macOS 14 or newer.
pub use super::ax::mouse::inspect;
use super::{Result, ToolError};
use crate::DesktopWindow;
use block2::RcBlock;
use image::RgbImage;
use objc2::AnyThread;
use objc2_core_graphics::{CGDataProvider, CGImage, CGMainDisplayID};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};
use std::{sync::mpsc, time::Duration};

/// Owned RGB pixels and window bounds from one capture request.
pub struct Snapshot {
    /// Process with keyboard focus, if accessible. May differ from the
    /// foreground app used to partition window metadata.
    pub keyboard_owner: Option<i32>,
    /// One pixel per logical point, excluding the host app and cursor.
    pub pixels: RgbImage,
    /// Visible layer-zero windows owned by the requested process.
    pub windows: Vec<DesktopWindow>,
    /// Other visible layer-zero windows.
    pub background: Vec<DesktopWindow>,
    /// Visible panels above layer zero, regardless of owner.
    pub panels: Vec<DesktopWindow>,
}

impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Snapshot")
            .field("dimensions", &self.pixels.dimensions())
            .finish_non_exhaustive()
    }
}

fn unavailable() -> ToolError {
    ToolError::UnsupportedResource("Cannot capture the main display.".into())
}

/// Capture the main display from a worker thread. The process ID partitions
/// window metadata only. This captures other apps too, so obtain user consent.
///
/// # Errors
/// Returns an error on timeout, missing screen access or invalid pixels.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Saturating float casts clip off-screen coordinates after rounding outwards"
)]
pub fn capture(pid: i32) -> Result<Snapshot> {
    if !objc2::available!(macos = 14.0) {
        return Err(unavailable());
    }
    let keyboard_owner = inspect::focused_pid();
    let (tx, rx) = mpsc::channel();
    let content = RcBlock::new(move |ptr: *mut SCShareableContent, _: *mut NSError| {
        // SAFETY: ScreenCaptureKit supplies a nullable content object valid
        // for the duration of this callback. The manager retains the blocks.
        unsafe {
            let Some(content) = ptr.as_ref() else {
                let _sent = tx.send(Err(unavailable()));
                return;
            };
            let Some(display) = content
                .displays()
                .iter()
                .find(|d| d.displayID() == CGMainDisplayID())
            else {
                let _sent = tx.send(Err(unavailable()));
                return;
            };
            let (Ok(width), Ok(height)) = (
                u32::try_from(display.width()),
                u32::try_from(display.height()),
            ) else {
                let _sent = tx.send(Err(unavailable()));
                return;
            };
            // System panels (including the launcher) can float over a
            // different foreground process. Preserve their geometry, then
            // resolve the owner at the requested pixel in the input path.
            let mut panels = Vec::new();
            let (windows, background): (Vec<_>, Vec<_>) = content
                .windows()
                .iter()
                .filter_map(|window| {
                    if !window.isOnScreen() || window.windowLayer() < 0 {
                        return None;
                    }
                    let owner = window.owningApplication()?.processID();
                    if owner == std::process::id().cast_signed() {
                        return None;
                    }
                    let r = window.frame();
                    let left = r.origin.x.floor() as u32;
                    let top = r.origin.y.floor() as u32;
                    let right = ((r.origin.x + r.size.width).ceil() as u32).min(width);
                    let bottom = ((r.origin.y + r.size.height).ceil() as u32).min(height);
                    let bounds = (left < right && top < bottom).then_some(DesktopWindow {
                        owner,
                        id: window.windowID(),
                        left,
                        top,
                        right,
                        bottom,
                    })?;
                    if window.windowLayer() > 0 {
                        panels.push(bounds);
                        None
                    } else {
                        Some(bounds)
                    }
                })
                .partition(|w| w.owner == pid);
            let own: Vec<_> = content
                .applications()
                .iter()
                .filter(|app| app.processID() == std::process::id().cast_signed())
                .collect();
            let filter = SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                SCContentFilter::alloc(),
                &display,
                &NSArray::from_retained_slice(&own),
                &NSArray::new(),
            );
            let config = SCStreamConfiguration::new();
            config.setShowsCursor(false);
            config.setWidth(width as usize);
            config.setHeight(height as usize);
            let result = tx.clone();
            let callback = RcBlock::new(move |image: *mut CGImage, _: *mut NSError| {
                let _sent = result.send(
                    rgb(image.as_ref())
                        .map(|pixels| Snapshot {
                            keyboard_owner,
                            pixels,
                            windows: windows.clone(),
                            background: background.clone(),
                            panels: panels.clone(),
                        })
                        .ok_or_else(unavailable),
                );
            });
            SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                &filter,
                &config,
                Some(&callback),
            );
        }
    });
    // SAFETY: The block captures an owned channel, valid until completion.
    unsafe {
        SCShareableContent::getShareableContentWithCompletionHandler(&content);
    }
    rx.recv_timeout(Duration::from_secs(6))
        .map_err(|_| unavailable())?
}
fn rgb(image: Option<&CGImage>) -> Option<RgbImage> {
    let (w, h) = (CGImage::width(image), CGImage::height(image));
    let stride = CGImage::bytes_per_row(image);
    if CGImage::bits_per_pixel(image) != 32
        || !(1..=8192).contains(&w)
        || !(1..=8192).contains(&h)
        || stride < w * 4
    {
        return None;
    }
    let bytes = CGDataProvider::data(CGImage::data_provider(image).as_deref())?.to_vec();
    let mut data = Vec::with_capacity(w * h * 3);
    for row in bytes.chunks_exact(stride).take(h) {
        for p in row.get(..w * 4)?.as_chunks::<4>().0 {
            data.extend([p[2], p[1], p[0]]);
        }
    }
    RgbImage::from_raw(w.try_into().ok()?, h.try_into().ok()?, data)
}
