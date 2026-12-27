//! A single user-visible input directed to an exact window.
use crate::{ComputerBackend, ComputerFuture, ComputerInspectWindowResult};
use roomkit_tools_core::{Definition, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Apply one action to a window returned by `computer_list_windows`.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComputerActInput {
    /// Window handle from this desktop.
    pub window_id: String,
    /// Input delivery for this action. Background is the default. Foreground brings this window
    /// forward for keyboard or pointer input. Omit for window positioning and focus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_mode: Option<ComputerDeliveryMode>,
    /// Return the target window's accessibility tree or a screenshot with the tree after this action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observe: Option<ComputerObservation>,
    /// One input or change to the window frame.
    pub action: ComputerAction,
}

/// Observation returned after an input, in the same tool result.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ComputerObservation {
    /// Read the resulting accessibility tree.
    Tree,
    /// Include the resulting window pixels alongside the tree.
    Screenshot,
}

/// How the desktop delivers keyboard and pointer input to the selected window.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ComputerDeliveryMode {
    /// Deliver input without bringing the window forward.
    Background,
    /// Bring the window forward and verify focus before delivering input.
    Foreground,
}

/// Mouse coordinates are window-local screenshot pixels. Frame coordinates are desktop units.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ComputerAction {
    /// Click the named accessibility row from the last inspection.
    ClickElement {
        /// Row number in brackets.
        row: u32,
        /// Exact accessible name of that row.
        name: String,
    },
    /// Left-click in window-local pixels.
    Click {
        /// Horizontal screenshot pixel.
        x: u32,
        /// Vertical screenshot pixel.
        y: u32,
    },
    /// Double-click in window-local pixels with Cua.
    DoubleClick {
        /// Horizontal screenshot pixel.
        x: u32,
        /// Vertical screenshot pixel.
        y: u32,
    },
    /// Right-click in window-local pixels with Cua.
    RightClick {
        /// Horizontal screenshot pixel.
        x: u32,
        /// Vertical screenshot pixel.
        y: u32,
    },
    /// Drag between two points inside the window.
    Drag {
        /// Starting horizontal pixel.
        from_x: u32,
        /// Starting vertical pixel.
        from_y: u32,
        /// Ending horizontal pixel.
        to_x: u32,
        /// Ending vertical pixel.
        to_y: u32,
    },
    /// Scroll at a window-local screenshot pixel. Positive lines scroll up and left. Cua supports one axis and at most 50 lines.
    Scroll {
        /// Horizontal screenshot pixel.
        x: u32,
        /// Vertical screenshot pixel.
        y: u32,
        /// Horizontal wheel movement in lines, from -100 to 100.
        delta_x: i32,
        /// Vertical wheel movement in lines, from -100 to 100.
        delta_y: i32,
    },
    /// Insert literal text in the focused field of the target window.
    TypeText {
        /// Literal UTF-8 text, up to 4096 bytes.
        text: String,
    },
    /// Send one key, optionally with modifier keys such as ctrl, shift, alt or cmd.
    PressKey {
        /// Key name or a single character. For a shifted symbol, send the base key with the modifier for the desktop keyboard layout (e.g. shift and = for + on US keyboards).
        key: String,
        /// Modifier keys held during this keypress.
        #[serde(default)]
        modifiers: Vec<String>,
    },
    /// Bring the selected window to the foreground without clicking. Omit `delivery_mode`.
    FocusWindow {},
    /// Move and resize the target window in desktop coordinates.
    SetWindowFrame {
        /// Left edge in desktop units.
        x: i32,
        /// Top edge in desktop units.
        y: i32,
        /// Positive width in desktop units.
        width: u32,
        /// Positive height in desktop units.
        height: u32,
    },
}

/// Driver receipt with optional window state after the action.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub struct ComputerActResult {
    /// Window to which the input was directed.
    pub window_id: String,
    /// Effect reported by the driver, when available.
    pub effect: Option<String>,
    /// Bounded driver feedback, including any suggested verification.
    pub message: String,
    /// State of the same window after input, when requested and available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<ComputerInspectWindowResult>,
}

/// Apply one action to the host-selected desktop.
#[derive(Clone, Debug)]
pub struct ComputerActTool {
    backend: Arc<dyn ComputerBackend>,
}

impl ComputerActTool {
    /// Use the same desktop as the observation tools.
    pub fn new(backend: Arc<dyn ComputerBackend>) -> Self {
        Self { backend }
    }

    /// Model-facing input and output contracts.
    pub fn definition() -> Definition {
        Definition::new::<ComputerActInput, ComputerActResult>(
            "computer_act",
            "Send one input or frame change to a listed desktop window. Pointer coordinates are window-local pixels.",
        )
    }

    /// Deliver one input.
    ///
    /// # Errors
    /// Reports invalid input, unsupported control, cancellation, transport or driver failures.
    pub fn call<'a>(
        &'a self,
        input: ComputerActInput,
        cancel: &'a CancellationToken,
    ) -> ComputerFuture<'a, ComputerActResult> {
        self.backend.act(input, cancel)
    }
}

impl ComputerAction {
    pub(super) fn validate(&self) -> Result<(), ToolError> {
        let valid = match self {
            Self::Click { .. }
            | Self::DoubleClick { .. }
            | Self::RightClick { .. }
            | Self::Drag { .. }
            | Self::FocusWindow {} => true,
            Self::ClickElement { name, .. } => (1..=512).contains(&name.len()),
            Self::TypeText { text } => (1..=4096).contains(&text.len()),
            Self::PressKey { key, modifiers } => {
                (1..=32).contains(&key.len())
                    && modifiers.len() <= 4
                    && modifiers.iter().all(|m| {
                        matches!(
                            m.as_str(),
                            "ctrl" | "shift" | "alt" | "option" | "cmd" | "meta" | "super"
                        )
                    })
            }
            Self::SetWindowFrame { width, height, .. } => *width > 0 && *height > 0,
            Self::Scroll {
                delta_x, delta_y, ..
            } => {
                let lines = delta_x.unsigned_abs().max(delta_y.unsigned_abs());
                if !(1..=100).contains(&lines) {
                    return Err(ToolError::InvalidInput(
                        "Use 1–100 scroll lines in at least one direction.".into(),
                    ));
                }
                true
            }
        };
        if valid {
            Ok(())
        } else {
            Err(ToolError::InvalidInput(
                "Use a named accessibility row, 1–4096 bytes of text, a single key with supported modifiers, or positive window dimensions.".into(),
            ))
        }
    }

    pub(super) fn request(self) -> Result<(&'static str, serde_json::Value), ToolError> {
        use serde_json::json;
        self.validate()?;
        match self {
            Self::Click { x, y } => Ok(("click", json!({ "x":x, "y":y }))),
            Self::DoubleClick { x, y } => Ok(("click", json!({ "x":x, "y":y, "count":2 }))),
            Self::RightClick { x, y } => Ok(("click", json!({ "x":x, "y":y, "button":"right" }))),
            Self::ClickElement { row, name } => Ok(("click", json!({ "row":row, "name":name }))),
            Self::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
            } => Ok((
                "drag",
                json!({ "from_x":from_x, "from_y":from_y, "to_x":to_x, "to_y":to_y }),
            )),
            Self::FocusWindow {} => Ok(("bring_to_front", json!({}))),
            Self::Scroll {
                x,
                y,
                delta_x,
                delta_y,
            } => {
                let (direction, amount) = scroll(delta_x, delta_y)?;
                Ok((
                    "scroll",
                    json!({"x": x, "y": y, "by": "line", "direction": direction, "amount": amount}),
                ))
            }
            Self::TypeText { text } => Ok(("type_text", json!({ "text":text,"literal":true }))),
            Self::PressKey { key, modifiers } => {
                Ok(("press_key", json!({ "key":key,"modifiers":modifiers })))
            }
            Self::SetWindowFrame {
                x,
                y,
                width,
                height,
            } => Ok((
                "set_window_frame",
                json!({ "x":x,"y":y,"width":width,"height":height }),
            )),
        }
    }
}

fn scroll(dx: i32, dy: i32) -> Result<(&'static str, u32), ToolError> {
    let direction = match (dx, dy) {
        (0, 1..=50) => "up",
        (0, -50..=-1) => "down",
        (1..=50, 0) => "left",
        (-50..=-1, 0) => "right",
        _ => {
            return Err(ToolError::UnsupportedResource(
                "Cua supports one scroll direction per action and at most 50 lines.".into(),
            ));
        }
    };
    Ok((direction, dx.unsigned_abs().max(dy.unsigned_abs())))
}
