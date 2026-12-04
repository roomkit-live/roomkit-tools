//! Desktop observation and input tools backed by a host-selected Cua Driver MCP command.
#![forbid(unsafe_code)]

mod action;
pub use action::{
    ComputerActInput, ComputerActResult, ComputerActTool, ComputerAction, ComputerDeliveryMode,
    ComputerObservation,
};
mod cua;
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
