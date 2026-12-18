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
    Label(String),
    Pixel([u32; 4]),
    Perform(String, bool),
    DoubleClick(String),
    Scroll(String, i32, i32),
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

    /// Resolve a visible control by its accessible label in the front window.
    /// This only resolves a target. Use [`Self::perform`] to move or click.
    ///
    /// # Errors
    /// Rejects empty or oversized labels and missing, ambiguous or covered controls.
    pub async fn label_target(&self, label: &str, cancel: &CancellationToken) -> Result<Value> {
        if label.trim().is_empty() || label.len() > 512 {
            return Err(roomkit_tools_core::ToolError::InvalidInput(
                "Use a nonempty control label of up to 512 bytes.".into(),
            ));
        }
        self.request(Request::Label(label.to_owned()), cancel).await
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

    /// Move once and send a native left double-click at a resolved target.
    /// The receipt distinguishes a completed pair from a stopped second click.
    ///
    /// # Errors
    /// Rejects changed targets, local interference, or a stopped session.
    pub async fn double_click(&self, target_id: &str, cancel: &CancellationToken) -> Result<Value> {
        self.request(Request::DoubleClick(target_id.to_owned()), cancel)
            .await
    }

    /// Move to a resolved main-display target and scroll in lines. Positive
    /// vertical values scroll up. No window screenshot or mouse button is used.
    ///
    /// # Errors
    /// Rejects zero or excessive deltas, stale hits, interruption or lost access.
    pub async fn scroll(
        &self,
        target_id: &str,
        delta_x: i32,
        delta_y: i32,
        cancel: &CancellationToken,
    ) -> Result<Value> {
        if !(1..=100).contains(&delta_x.unsigned_abs().max(delta_y.unsigned_abs())) {
            return Err(roomkit_tools_core::ToolError::InvalidInput(
                "Use 1–100 scroll lines in at least one direction.".into(),
            ));
        }
        self.request(
            Request::Scroll(target_id.to_owned(), delta_x, delta_y),
            cancel,
        )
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
