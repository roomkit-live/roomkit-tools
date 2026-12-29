//! Host-only primary display. No window tool can select this input scope.
use super::{
    CuaDriver, Session, invalid, object, receipt, screenshot, session::bounded, structured,
};
use crate::{ComputerAction, MAX_WINDOWS, capture::PixelSize};
use roomkit_tools_core::ToolError;
use roomkit_tools_image::ImagePayload;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_util::sync::CancellationToken;

static NEXT_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct Desktop {
    session: Option<Session>,
    frame: Option<(u64, Frame)>,
}

impl Desktop {
    pub(super) fn invalidate(&mut self) {
        self.frame = None;
    }
}

#[derive(PartialEq)]
struct Frame {
    image: ImagePayload,
    size: PixelSize,
    screen_width: u32,
    screen_height: u32,
    scale_factor: f64,
    windows: Option<Vec<Window>>,
}

#[derive(Deserialize)]
struct Metadata {
    display: String,
    screen_width: u32,
    screen_height: u32,
    scale_factor: f64,
    windows: Option<Vec<DriverWindow>>,
}

#[derive(Deserialize)]
struct DriverWindow {
    pid: u32,
    window_id: u64,
    bounds: Bounds,
}

#[derive(Deserialize, Serialize, PartialEq)]
struct Bounds {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

#[derive(Serialize, PartialEq)]
struct Window {
    window_id: String,
    bounds: Bounds,
}

fn window_bounds(windows: Vec<DriverWindow>) -> Result<Vec<Window>, ToolError> {
    if windows.len() > MAX_WINDOWS {
        return Err(ToolError::LimitExceeded(
            "Too many desktop windows to verify.".into(),
        ));
    }
    windows
        .into_iter()
        .map(|w| {
            if w.pid == 0 || w.window_id == 0 || w.bounds.width == 0 || w.bounds.height == 0 {
                return Err(invalid("Invalid window identity or bounds on the desktop."));
            }
            Ok(Window {
                window_id: format!("{}:{}", w.pid, w.window_id),
                bounds: w.bounds,
            })
        })
        .collect()
}

impl Frame {
    async fn read(session: &Session) -> Result<Self, ToolError> {
        let response = session.send("get_desktop_state", Map::new()).await?;
        let data = response.structured_content;
        if data.as_ref().is_some_and(|state| {
            state
                .get("screenshot_frame_valid")
                .is_some_and(|v| v != true)
                || state.get("screenshot_error").is_some_and(|v| !v.is_null())
        }) {
            return Err(invalid("Cua could not verify the desktop capture."));
        }
        let (image, size) = screenshot(response.content, false)?;
        if data.as_ref().and_then(PixelSize::reported).as_ref() != Some(&size) {
            return Err(invalid(
                "Desktop screenshot dimensions disagree with the driver.",
            ));
        }
        let display: Metadata = structured(data)?;
        if display.display != "primary"
            || display.screen_width == 0
            || display.screen_height == 0
            || !display.scale_factor.is_finite()
            || display.scale_factor <= 0.0
        {
            return Err(invalid(
                "Expected primary display geometry from Cua Driver.",
            ));
        }
        let windows = display.windows.map(window_bounds).transpose()?;
        Ok(Self {
            image,
            size,
            screen_width: display.screen_width,
            screen_height: display.screen_height,
            scale_factor: display.scale_factor,
            windows,
        })
    }

    fn export(&self, sequence: u64) -> Value {
        json!({
            "sequence": sequence, "display": "primary", "screenshot": self.image,
            "screenshot_width": self.size.width, "screenshot_height": self.size.height,
            "screen_width": self.screen_width, "screen_height": self.screen_height,
            "scale_factor": self.scale_factor, "windows": self.windows,
        })
    }
}

impl CuaDriver {
    /// Capture the entire primary display for a trusted host. Returns a single-use
    /// sequence, PNG screenshot, pixel and screen dimensions, scale factor and
    /// any window handles and bounds supplied with the frame. Clones share the session.
    ///
    /// # Errors
    /// Reports cancellation, timeout, transport, capture and geometry failures.
    pub async fn capture_desktop(&self, cancel: &CancellationToken) -> Result<Value, ToolError> {
        bounded(cancel, async || {
            let mut desktop = self.desktop.lock().await;
            desktop.invalidate();
            // Take ownership during I/O so a dropped future kills the child too.
            let session = match desktop.session.take() {
                Some(session) => session,
                None => Session::open(self).await?,
            };
            let frame = Frame::read(&session).await?;
            let sequence = NEXT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let result = frame.export(sequence);
            desktop.frame = Some((sequence, frame));
            desktop.session = Some(session);
            Ok(result)
        })
        .await
    }

    /// Deliver one physical pointer action on the primary display in screenshot
    /// pixels. Accepts `move_cursor`, `click`, `double_click`, `right_click`, `drag` or `scroll`.
    /// `move_cursor` needs Cua Driver 0.87.0 or later.
    /// The application at the point receives it, even when it is not in front.
    /// Use the window tools for keyboard input. Never forward unapproved model input.
    ///
    /// # Errors
    /// Rejects a stale sequence, changed frame or invalid gesture before dispatch.
    /// Cancellation and transport errors after dispatch do not imply the action failed.
    pub async fn act_desktop(
        &self,
        sequence: u64,
        action: Value,
        cancel: &CancellationToken,
    ) -> Result<Value, ToolError> {
        bounded(cancel, async || {
            let (name, arguments) = pointer_request(action)?;
            let mut desktop = self.desktop.lock().await;
            let Some((current, frame)) = &desktop.frame else {
                return Err(stale());
            };
            if sequence != *current {
                return Err(stale());
            }
            frame.size.check_points(&arguments)?;
            let (_, approved) = desktop.frame.take().ok_or_else(stale)?;
            let session = desktop.session.take().ok_or_else(stale)?;
            if Frame::read(&session).await? != approved {
                return Err(stale());
            }
            if cancel.is_cancelled() {
                return Err(ToolError::Cancelled);
            }
            let response = session.send(name, arguments).await?;
            desktop.session = Some(session);
            let (effect, message) = receipt(&response);
            Ok(json!({"effect":effect, "message":message}))
        })
        .await
    }

    /// Release the primary display session and invalidate its last frame.
    /// A later capture starts a new session.
    pub async fn close_desktop(&self) {
        *self.desktop.lock().await = Desktop::default();
    }
}

fn stale() -> ToolError {
    ToolError::InvalidInput(
        "Desktop frame changed or expired. Capture and approve a new frame.".into(),
    )
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Motion {
    MoveCursor { x: u32, y: u32 },
}

fn pointer_request(action: Value) -> Result<(&'static str, Map<String, Value>), ToolError> {
    let unsupported = || ToolError::InvalidInput("Expected one desktop pointer action.".into());
    let (name, args) = if action.get("type").and_then(Value::as_str) == Some("move_cursor") {
        let Motion::MoveCursor { x, y } =
            serde_json::from_value(action).map_err(|_| unsupported())?;
        ("hover", json!({"x":x,"y":y}))
    } else {
        use ComputerAction::{Click, DoubleClick, Drag, RightClick, Scroll};
        let action: ComputerAction = serde_json::from_value(action).map_err(|_| unsupported())?;
        match action {
            Click { .. } | DoubleClick { .. } | RightClick { .. } | Scroll { .. } | Drag { .. } => {
                action.request()?
            }
            ComputerAction::ClickElement { .. }
            | ComputerAction::TypeText { .. }
            | ComputerAction::PressKey { .. }
            | ComputerAction::FocusWindow {}
            | ComputerAction::SetWindowFrame { .. } => return Err(unsupported()),
        }
    };
    // Cua rejects a target combined with legacy scope or window identifiers.
    let mut args = object(args)?;
    args.insert(
        "target".into(),
        json!({"kind":"desktop","display_id":"primary"}),
    );
    // The host approved this exact point. On macOS Cua otherwise refuses one over
    // an application that is not in front.
    args.insert("delivery_mode".into(), "foreground".into());
    Ok((name, args))
}
