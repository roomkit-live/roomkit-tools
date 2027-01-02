//! What a backend can tell about the screen.
use crate::{AppId, Result};
use image::RgbImage;
use std::fmt;

/// A visible window in screenshot pixels, clipped to the controlled display.
/// The right and bottom edges are exclusive. No title is collected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopWindow {
    /// The application, comparable with [`crate::ForegroundBackend::foreground`].
    pub owner: AppId,
    /// Identifier given by the window system.
    pub id: u32,
    /// First column.
    pub left: u32,
    /// First row.
    pub top: u32,
    /// One past the last column.
    pub right: u32,
    /// One past the last row.
    pub bottom: u32,
}

/// What is known about the surfaces in an image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Surfaces {
    /// The host is not in the image. [`Frame::windows`], [`Frame::background`]
    /// and [`Frame::panels`] describe the rest.
    Listed,
    /// A single composited image. Only the host's own windows have known
    /// bounds. The other lists are empty and prove nothing.
    Composited {
        /// The host's windows in the image.
        own: Vec<DesktopWindow>,
    },
}

/// One image of the controlled display, without the pointer.
#[derive(Clone)]
pub struct Frame {
    /// The application that has the keyboard, which can be a system panel in
    /// front of the foreground application.
    pub keyboard_owner: Option<AppId>,
    /// Which display this is, where the controlled one can change. Compare it
    /// with [`crate::ForegroundBackend::display`]. None elsewhere.
    pub display: Option<DisplayArea>,
    /// One pixel per logical point.
    pub pixels: RgbImage,
    /// Whether the lists below are complete.
    pub surfaces: Surfaces,
    /// Ordinary windows of the requested application.
    pub windows: Vec<DesktopWindow>,
    /// Ordinary windows of the other applications.
    pub background: Vec<DesktopWindow>,
    /// Windows above the ordinary ones, whoever owns them.
    pub panels: Vec<DesktopWindow>,
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Frame")
            .field("dimensions", &self.pixels.dimensions())
            .finish_non_exhaustive()
    }
}

/// Reads frames for one request. It stays on the thread that created it, and
/// dropping it ends the capture.
pub trait FrameReader {
    /// Capture the controlled display. `app` only sorts the windows: the image
    /// shows every application, so obtain consent first.
    ///
    /// # Errors
    /// Fails without screen access or without a recent image.
    fn capture(&mut self, app: AppId) -> Result<Frame>;
}

/// Where the controlled display is among the host's windows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayArea {
    /// Left edge, in the physical pixels that position the host's windows.
    pub left: f64,
    /// Top edge.
    pub top: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
    /// Size of one screenshot pixel in the same unit.
    pub scale: f64,
}

/// The accessible names found at one control, from the innermost label to the
/// control itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Labels {
    /// The names, without the empty ones.
    pub names: Vec<String>,
    /// False if an application was asked and did not finish answering. The
    /// control can then have another name than those listed.
    pub answered: bool,
    /// The control hides what is typed, as a password field does. Only read for
    /// the control that has the keyboard. False proves nothing: an application
    /// can hide a text without saying so.
    pub secure: bool,
}

impl Labels {
    /// A complete answer.
    #[must_use]
    pub fn known(names: Vec<String>) -> Self {
        Self {
            names,
            answered: true,
            secure: false,
        }
    }

    /// No answer in time.
    #[must_use]
    pub fn unanswered() -> Self {
        Self {
            names: Vec::new(),
            answered: false,
            secure: false,
        }
    }
}
