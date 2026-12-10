use roomkit_tools_image::ImagePayload;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Which pixels `screen_capture` returns.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScreenCaptureTarget {
    /// The frontmost window that does not belong to the host application.
    #[default]
    Window,
    /// The whole main display.
    Screen,
}

/// Capture what the person sees.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenCaptureInput {
    /// "window" (default) for the frontmost window, "screen" for the whole main display.
    #[serde(default)]
    pub target: ScreenCaptureTarget,
}

/// A prepared capture and what it shows.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ScreenCaptureResult {
    /// What was captured.
    pub target: ScreenCaptureTarget,
    /// Application that owns the captured window, when the desktop reports it.
    pub application: Option<String>,
    /// Title of the captured window, when the desktop reports it.
    pub title: Option<String>,
    /// Captured width in pixels, before preparation.
    pub original_width: u32,
    /// Captured height in pixels, before preparation.
    pub original_height: u32,
    /// Prepared image width.
    pub width: u32,
    /// Prepared image height.
    pub height: u32,
    /// Whether the capture was reduced to fit the host's maximum edge or byte budget.
    pub resized: bool,
    /// Complete PNG of the capture, for a vision-capable model.
    pub image: ImagePayload,
}

/// List the cameras.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CameraListInput {}

/// A camera of this computer.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct CameraInfo {
    /// The camera's name as the system shows it, which `camera_capture` accepts.
    pub name: String,
    /// The system's identifier of the camera, which `camera_capture` also
    /// accepts, for two cameras of the same name.
    pub id: String,
    /// Whether `camera_capture` takes the photo with this camera when none is named.
    pub default: bool,
}

/// The cameras of this computer.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct CameraListResult {
    /// The cameras, the default one first.
    pub cameras: Vec<CameraInfo>,
}

/// Take a photo with a camera.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CameraCaptureInput {
    /// The camera, by its name or id from `camera_list`; omit it for the default camera.
    pub camera: Option<String>,
}

/// A prepared photo and the camera that took it.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct CameraCaptureResult {
    /// Name of the camera that took the photo.
    pub camera: String,
    /// Photo width in pixels, before preparation.
    pub original_width: u32,
    /// Photo height in pixels, before preparation.
    pub original_height: u32,
    /// Prepared image width.
    pub width: u32,
    /// Prepared image height.
    pub height: u32,
    /// Whether the photo was reduced to fit the host's maximum edge or byte budget.
    pub resized: bool,
    /// Complete JPEG of the photo, without its metadata, for a vision-capable model.
    pub image: ImagePayload,
}

/// Read the text on the clipboard.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipboardReadInput {}

/// The clipboard's text.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ClipboardReadResult {
    /// The text, empty when the clipboard holds none.
    pub text: String,
    /// The text was cut at the host's byte limit.
    pub truncated: bool,
}

/// Put text on the clipboard.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipboardWriteInput {
    /// The text to copy.
    pub text: String,
}

/// What was copied.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ClipboardWriteResult {
    /// Characters now on the clipboard.
    pub chars: usize,
}

/// Paste text where the keyboard focus is.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipboardPasteInput {
    /// The text to paste.
    pub text: String,
}

/// What was pasted, and how.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ClipboardPasteResult {
    /// Characters put on the clipboard and pasted.
    pub chars: usize,
    /// The paste shortcut pressed, such as "cmd+v" or "ctrl+shift+v".
    pub keys: String,
}

/// List the installed applications.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AppListInput {}

/// Installed applications, by the names `app_open` accepts.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct AppListResult {
    /// Application names in alphabetical order.
    pub applications: Vec<String>,
    /// More applications were installed than the listing returns.
    pub truncated: bool,
}

/// Open an application, a URL, or a URL in an application.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AppOpenInput {
    /// Installed application to open, by name, such as "Google Chrome" or "Chrome".
    pub application: Option<String>,
    /// An http, https or mailto URL, opened in `application` or else in the default application.
    pub url: Option<String>,
}

/// What was opened.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct AppOpenResult {
    /// The installed application's full name, when one was requested.
    pub application: Option<String>,
    /// The URL that was opened, if any.
    pub url: Option<String>,
}

/// Name the application and window in front.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActiveWindowInput {}

/// The window the person is looking at.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ActiveWindowResult {
    /// Application that owns the window, when the desktop reports it.
    pub application: Option<String>,
    /// Window title, when the desktop reports it.
    pub title: Option<String>,
    /// Address of the page shown, when the window is a browser that tells it.
    pub url: Option<String>,
}

/// Read the text the person selected.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectedTextInput {}

/// The selected text.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct SelectedTextResult {
    /// The selection, empty when nothing is selected.
    pub text: String,
    /// The text was cut at the host's byte limit.
    pub truncated: bool,
    /// The selection was copied to read it: the clipboard now holds it.
    pub copied: bool,
    /// The application whose selection was read, when the desktop tells it
    /// (macOS: the application in front).
    pub application: Option<String>,
}

/// Read or change the output volume.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioVolumeInput {
    /// New volume from 0 to 100; omit to keep it.
    pub level: Option<u8>,
    /// true to mute, false to unmute; omit to keep it.
    pub muted: Option<bool>,
}

/// The output volume after the call.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct AudioVolumeResult {
    /// Volume from 0 to 100.
    pub level: u8,
    /// Whether the output is muted.
    pub muted: bool,
}

/// A media key.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MediaAction {
    /// Play, or pause what is playing.
    PlayPause,
    /// Next track.
    Next,
    /// Previous track.
    Previous,
}

/// Press a media key for the player in use.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MediaControlInput {
    /// `play_pause`, `next` or `previous`.
    pub action: MediaAction,
}

/// The media key pressed.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct MediaControlResult {
    /// The action sent to the player.
    pub action: MediaAction,
}

/// Start a timer.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimerStartInput {
    /// Length of the timer in seconds, from 1 to 86,400 (24 hours).
    pub seconds: u32,
    /// What the timer is for, in the person's words, shown when it ends.
    pub label: Option<String>,
}

/// What runs a timer.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TimerClock {
    /// The system's clock application, through the shortcut the host names.
    System,
    /// This application, which shows a notification when the timer ends.
    Host,
}

/// The timer started.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct TimerStartResult {
    /// Length of the timer in seconds.
    pub seconds: u32,
    /// What the timer is for, when given.
    pub label: Option<String>,
    /// What runs it: the system's clock application or this application.
    pub runs_in: TimerClock,
    /// The number of a timer this application runs, for `timer_cancel`; none
    /// for a timer in the system's clock application.
    pub id: Option<u64>,
}

/// List the timers this application runs.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimerListInput {}

/// A timer this application runs.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct TimerInfo {
    /// Its number.
    pub id: u64,
    /// Its length in seconds.
    pub seconds: u32,
    /// What it is for, when given.
    pub label: Option<String>,
    /// Seconds left before it rings, rounded up.
    pub remaining_seconds: u32,
}

/// The timers this application runs.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct TimerListResult {
    /// The running timers, by number.
    pub timers: Vec<TimerInfo>,
}

/// Cancel a timer this application runs.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimerCancelInput {
    /// The timer's number from `timer_start` or `timer_list`; may be omitted
    /// when only one runs.
    pub id: Option<u64>,
}

/// The timer cancelled.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct TimerCancelResult {
    /// The timer, with the time it had left.
    pub cancelled: TimerInfo,
}

/// Host-owned limits of the local desktop.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopLimits {
    /// Maximum clipboard text bytes, read or written (default 100,000).
    pub max_text_bytes: usize,
    /// Maximum width or height of a prepared capture or photo (default 1,568);
    /// no upscaling.
    pub max_edge: usize,
    /// Maximum encoded bytes of a capture or photo (default 4 MiB). An image
    /// over it is made again with an edge three quarters as long until it fits.
    pub max_image_bytes: usize,
    /// Deadline of each call, helper programs included (default 10 seconds).
    pub timeout_ms: usize,
}

impl Default for DesktopLimits {
    fn default() -> Self {
        Self {
            max_text_bytes: 100_000,
            max_edge: 1568,
            max_image_bytes: 4 * 1024 * 1024,
            timeout_ms: 10_000,
        }
    }
}
