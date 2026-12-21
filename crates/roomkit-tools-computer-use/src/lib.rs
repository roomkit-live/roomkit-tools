//! Desktop observation and input tools for a host-selected backend.
#![deny(unsafe_code)]

#[forbid(unsafe_code)]
mod capture;
mod display;
#[forbid(unsafe_code)]
mod grid;
mod native;
mod views;
pub use display::{CursorStatus, NativeCursor, NativeScreen};
#[cfg(all(target_os = "macos", feature = "macos-desktop"))]
pub use native::desktop;
#[cfg(target_os = "macos")]
pub use native::{ForegroundInput, PointerHold, PointerTravel};

#[cfg(all(target_os = "macos", feature = "macos-desktop"))]
/// A visible window in logical points, clipped to the main display.
/// The right and bottom edges are exclusive. No title is collected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopWindow {
    /// Process identifier.
    pub owner: i32,
    /// Window server identifier.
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
pub use native::{NativeDriver, NativeMouse};
pub use views::{ClickSequence, DesktopViews};

const MAX_TEXT: usize = 100_000;
const MAX_WINDOWS: usize = 256;
const MAX_IMAGE: usize = 4 * 1024 * 1024;

#[forbid(unsafe_code)]
mod action;
pub use action::{
    ComputerActInput, ComputerActResult, ComputerActTool, ComputerAction, ComputerDeliveryMode,
    ComputerObservation,
};
#[forbid(unsafe_code)]
mod cua;
#[forbid(unsafe_code)]
mod types;

pub use cua::CuaDriver;
pub use types::{
    ComputerInspectWindowInput, ComputerInspectWindowResult, ComputerListWindowsInput,
    ComputerListWindowsResult, ComputerWindow,
};

use roomkit_tools_core::{Definition, Output, ToolError};
use std::{fmt::Debug, future::Future, pin::Pin, sync::Arc};
use tokio_util::sync::CancellationToken;

/// An asynchronous desktop observation.
pub type ComputerFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<Output<T>, ToolError>> + Send + 'a>>;

/// A host-selected desktop. Implementations bound their results, honour cancellation,
/// and include pixels only when requested. Handles belong to their own desktop.
pub trait ComputerBackend: Debug + Send + Sync {
    /// Whether the host can offer this configured backend. Discovery must not
    /// start a process, connect to a desktop or read any window content.
    /// Backends supplied directly by the host are available by default.
    fn is_available(&self) -> bool {
        true
    }

    /// Apply one action. Observation-only implementations keep their existing behavior.
    fn act<'a>(
        &'a self,
        _input: ComputerActInput,
        _cancel: &'a CancellationToken,
    ) -> ComputerFuture<'a, ComputerActResult> {
        Box::pin(async {
            Err(ToolError::UnsupportedResource(
                "This desktop backend only supports observation.".into(),
            ))
        })
    }

    /// List windows on this desktop.
    fn list_windows<'a>(
        &'a self,
        arguments: ComputerListWindowsInput,
        cancel: &'a CancellationToken,
    ) -> ComputerFuture<'a, ComputerListWindowsResult>;
    /// Observe the window identified by a handle from this desktop.
    fn inspect_window<'a>(
        &'a self,
        arguments: ComputerInspectWindowInput,
        cancel: &'a CancellationToken,
    ) -> ComputerFuture<'a, ComputerInspectWindowResult>;
}

fn window_list(
    listed: impl ExactSizeIterator<Item = ComputerWindow>,
) -> Result<Output<ComputerListWindowsResult>, ToolError> {
    let mut truncated = listed.len() > MAX_WINDOWS;
    let mut windows = Vec::new();
    let mut lines = Vec::new();
    let mut bytes = 0;
    for window in listed.take(MAX_WINDOWS) {
        let line = serde_json::to_string(&window).map_err(|e| ToolError::Io {
            operation: "encode window list",
            source: e.into(),
        })?;
        bytes += line.len() + 1;
        if bytes > MAX_TEXT {
            truncated = true;
            break;
        }
        lines.push(line);
        windows.push(window);
    }
    if windows.is_empty() && !truncated {
        lines.push("No visible windows.".into());
    }
    if truncated {
        lines.push("[window list truncated]".into());
    }
    Ok(Output::new(
        ComputerListWindowsResult { windows, truncated },
        lines.join("\n"),
    ))
}

/// Enumerate the visible windows on the configured desktop.
#[derive(Clone, Debug)]
pub struct ComputerListWindowsTool {
    backend: Arc<dyn ComputerBackend>,
}

impl ComputerListWindowsTool {
    /// Use the desktop selected by the host.
    pub fn new(backend: Arc<dyn ComputerBackend>) -> Self {
        Self { backend }
    }

    /// The model-facing contract.
    pub fn definition() -> Definition {
        Definition::new::<ComputerListWindowsInput, ComputerListWindowsResult>(
            "computer_list_windows",
            "List visible windows with their application, title and window_id. Pass an ID to computer_inspect_window.",
        )
    }

    /// Read a fresh window list.
    ///
    /// # Errors
    /// Reports cancellation, deadline, transport and invalid driver responses.
    pub async fn call(
        &self,
        arguments: ComputerListWindowsInput,
        cancel: &CancellationToken,
    ) -> Result<Output<ComputerListWindowsResult>, ToolError> {
        self.backend.list_windows(arguments, cancel).await
    }
}

/// Read one window, optionally returning pixels for a vision-capable model.
#[derive(Clone, Debug)]
pub struct ComputerInspectWindowTool {
    backend: Arc<dyn ComputerBackend>,
}

impl ComputerInspectWindowTool {
    /// Use the same desktop as the listing tool.
    pub fn new(backend: Arc<dyn ComputerBackend>) -> Self {
        Self { backend }
    }

    /// The model-facing contract.
    pub fn definition() -> Definition {
        Definition::new::<ComputerInspectWindowInput, ComputerInspectWindowResult>(
            "computer_inspect_window",
            "Read the accessibility tree of the window_id from computer_list_windows. Set include_screenshot to true to see the window and its local pixel bounds, including controls missing from the accessibility tree. Add coordinate_grid=true to locate a button using labeled pixel guides.",
        )
    }

    /// Read a fresh accessibility tree and any requested screenshot.
    ///
    /// # Errors
    /// Reports invalid identifiers, unavailable windows, cancellation, deadlines and backend errors.
    pub async fn call(
        &self,
        arguments: ComputerInspectWindowInput,
        cancel: &CancellationToken,
    ) -> Result<Output<ComputerInspectWindowResult>, ToolError> {
        if arguments.coordinate_grid && !arguments.include_screenshot {
            return Err(ToolError::InvalidInput(
                "A coordinate grid requires include_screenshot=true.".into(),
            ));
        }
        self.backend.inspect_window(arguments, cancel).await
    }
}

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
