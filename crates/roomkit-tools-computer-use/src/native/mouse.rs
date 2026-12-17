//! Explicit host capability for a physical mouse gesture on the main display.
//! Separate from the window-bound driver and unreachable through `computer_act`.
use super::{NativeDriver, Result, check};
use serde_json::Value;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only the macOS backend reads the request fields")
)]
pub(super) enum Request {
    Dock,
    Pixel([u32; 4]),
    Perform(String, bool),
}

/// A local macOS physical mouse session. Construction neither observes nor moves the pointer.
/// Only give this capability to a host allowed to move the real mouse.
#[derive(Clone, Debug, Default)]
pub struct NativeMouse {
    driver: NativeDriver,
    #[cfg(target_os = "macos")]
    salt: std::hash::RandomState,
    gate: Arc<tokio::sync::Mutex<()>>,
}

impl NativeMouse {
    /// Start a separate session with no window or keyboard control.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Read the main display's Dock in visual order. Non-apps have no handle.
    ///
    /// # Errors
    /// Returns an error without macOS Accessibility access or a visible Dock.
    pub async fn dock_items(&self, cancel: &CancellationToken) -> Result<Value> {
        self.request(Request::Dock, cancel).await
    }

    /// Resolve a pixel of a full main-display image with the supplied width and height.
    ///
    /// # Errors
    /// Rejects invalid pixels and inaccessible or protected targets.
    pub async fn target(
        &self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        cancel: &CancellationToken,
    ) -> Result<Value> {
        self.request(Request::Pixel([x, y, width, height]), cancel)
            .await
    }

    /// Move the system pointer onto a resolved target and optionally left-click it.
    /// The receipt reports dispatch, never the application's resulting state.
    ///
    /// # Errors
    /// Rejects changed targets, local interference, or a stopped session.
    pub async fn perform(
        &self,
        target_id: &str,
        click: bool,
        cancel: &CancellationToken,
    ) -> Result<Value> {
        self.request(Request::Perform(target_id.to_owned(), click), cancel)
            .await
    }

    /// Enable or drain bounded pointer telemetry, in desktop points.
    #[must_use]
    pub fn cursor_events(&self) -> Vec<Value> {
        self.driver.cursor_events()
    }

    /// Permanently cancel this session and all clones, including pending gestures.
    pub fn stop(&self) {
        self.driver.stop();
    }

    async fn request(&self, action: Request, cancel: &CancellationToken) -> Result<Value> {
        let stop = &self.driver.session.stop;
        check(stop)?;
        let work = async {
            let permit = Arc::clone(&self.gate).lock_owned().await;
            #[cfg(target_os = "macos")]
            let context = (self.salt.clone(), self.driver.session.cursor.get().cloned());
            self.driver
                .run(stop, move |_, token| {
                    let _permit = permit;
                    #[cfg(target_os = "macos")]
                    {
                        super::macos::dispatch_mouse(&context.0, context.1.as_ref(), action, token)
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        drop(action);
                        check(token)?;
                        Err(roomkit_tools_core::ToolError::UnsupportedResource(
                            "System mouse requires macOS.".into(),
                        ))
                    }
                })
                .await
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(roomkit_tools_core::ToolError::Cancelled),
            () = stop.cancelled() => Err(roomkit_tools_core::ToolError::Cancelled),
            result = work => result,
        }
    }
}
