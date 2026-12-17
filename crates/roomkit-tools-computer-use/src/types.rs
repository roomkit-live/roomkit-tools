use roomkit_tools_image::ImagePayload;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// List visible windows on the configured desktop.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComputerListWindowsInput {}

/// One window in the desktop's current list.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ComputerWindow {
    /// Window handle for use with the same desktop while the window exists.
    pub window_id: String,
    /// Application that owns the window, when reported by the driver.
    pub application: Option<String>,
    /// Window title as reported by the desktop.
    pub title: String,
}

/// Windows in driver order.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub struct ComputerListWindowsResult {
    /// The visible windows with their handles.
    pub windows: Vec<ComputerWindow>,
    /// More windows existed than the output limit allowed.
    pub truncated: bool,
}

/// Inspect a window returned by the list tool.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComputerInspectWindowInput {
    /// Window handle from the same desktop.
    pub window_id: String,
    /// Include window pixels as a separate payload. Defaults to false.
    #[serde(default)]
    pub include_screenshot: bool,
    /// Label a requested screenshot with window-local pixel rulers for aiming a click or drag.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub coordinate_grid: bool,
}

/// An observation of one window.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub struct ComputerInspectWindowResult {
    /// Handle of the inspected window.
    pub window_id: String,
    /// Accessibility tree in reading order.
    pub accessibility_tree: String,
    /// The backend or the tool clipped the accessibility tree.
    pub truncated: bool,
    /// Encoded window image when requested.
    pub screenshot: Option<ImagePayload>,
}
