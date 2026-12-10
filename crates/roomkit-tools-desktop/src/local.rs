//! The desktop of the host's own session, through the system's helper programs.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use roomkit_tools_core::{Output, ToolError, append_facts};
use tokio_util::sync::CancellationToken;

use crate::apps::{self, App, Launch};
use crate::camera::{self, Picture};
use crate::capture::{self, Encoding, MAX_CAPTURE_BYTES};
use crate::helper::{self, Ran};
use crate::linux::Board;
use crate::macos::{Selected, Selection};
use crate::platform::Platform;
use crate::timer::{self, Timers};
use crate::{
    ActiveWindowInput, ActiveWindowResult, AppListInput, AppListResult, AppOpenInput,
    AppOpenResult, AudioVolumeInput, AudioVolumeResult, CameraCaptureInput, CameraCaptureResult,
    CameraListInput, CameraListResult, ClipboardPasteInput, ClipboardPasteResult,
    ClipboardReadInput, ClipboardReadResult, ClipboardWriteInput, ClipboardWriteResult,
    DesktopBackend, DesktopFuture, DesktopLimits, MediaAction, MediaControlInput,
    MediaControlResult, ScreenCaptureInput, ScreenCaptureResult, ScreenCaptureTarget,
    SelectedTextInput, SelectedTextResult, TimerCancelInput, TimerCancelResult, TimerClock,
    TimerListInput, TimerListResult, TimerStartInput, TimerStartResult, linux, macos,
};

/// Applications returned by one listing.
const MAX_LISTED: usize = 1000;

/// The kind of graphical session the host runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Session {
    MacOs,
    X11,
    Wayland,
    #[cfg(windows)]
    Windows,
}

/// What a capture showed, besides its pixels.
#[derive(Debug, Default)]
pub(crate) struct Shot {
    pub application: Option<String>,
    pub title: Option<String>,
}

/// Serve `tool` on the host's platform, or say why it cannot be served there.
fn platform_for(tool: &str) -> Result<Platform, ToolError> {
    let platform = Platform::current();
    platform.check(tool)?;
    Ok(platform)
}

/// Press Ctrl+V through the desktop's `RemoteDesktop` portal (GNOME, KDE).
#[cfg_attr(
    not(target_os = "linux"),
    expect(clippy::unused_async, reason = "the portals are Linux only")
)]
async fn portal_paste(
    desktop: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<&'static str, ToolError> {
    #[cfg(target_os = "linux")]
    {
        crate::portal::press_paste(desktop, deadline, cancel).await?;
        Ok("ctrl+v")
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (deadline, cancel);
        Err(ToolError::UnsupportedResource(format!(
            "clipboard_paste is not supported on {desktop} under Wayland on this system."
        )))
    }
}

/// Copy the whole screen through the desktop's `Screenshot` portal (GNOME,
/// KDE): it offers no way to copy one window without asking the person.
#[cfg_attr(
    not(target_os = "linux"),
    expect(clippy::unused_async, reason = "the portals are Linux only")
)]
async fn portal_capture(
    desktop: &str,
    target: ScreenCaptureTarget,
    file: &std::path::Path,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    if target == ScreenCaptureTarget::Window {
        return Err(ToolError::UnsupportedResource(format!(
            "Capturing the focused window is not supported on {desktop} under Wayland; capture target \"screen\" instead."
        )));
    }
    #[cfg(target_os = "linux")]
    {
        crate::portal::capture_screen(desktop, file, deadline, cancel).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (file, deadline, cancel);
        Err(ToolError::UnsupportedResource(format!(
            "screen_capture is not supported on {desktop} under Wayland on this system."
        )))
    }
}

/// Refuse Windows on a build for another system, where `Platform::current`
/// never finds it.
#[cfg(not(windows))]
fn windows_only() -> ToolError {
    ToolError::UnsupportedResource("Windows is driven only by a build for Windows.".into())
}

/// The graphical session that serves `tool`.
fn session_for(tool: &str) -> Result<Session, ToolError> {
    platform_for(tool)?.session()
}

/// The host's own desktop: macOS, Windows, or a Linux X11 or Wayland session.
///
/// What it serves depends on the system and the desktop, found from the build
/// target and the environment: everything on macOS, Windows and X11; all but
/// `active_window` under Wayland, where `clipboard_paste` and `screen_capture`
/// go through the desktop portals on GNOME and KDE Plasma, which ask the
/// person; without a graphical session, only the cameras, `audio_volume` and
/// `media_control`. A tool it does not serve reports an unsupported resource
/// naming the platform, before any program runs.
///
/// Calls run the system's helper programs with the host's environment:
/// `pbcopy`, `pbpaste`, `osascript`, `screencapture` and `open` on macOS;
/// `xclip`, `xdotool`, `xprop` and `maim` or `import` on X11; `wl-copy`,
/// `wl-paste`, `wtype` and `grim` on Wayland; `gtk-launch` or `gio`,
/// `xdg-open`, `wpctl` or `pactl`, `playerctl`, `notify-send` and `ffmpeg` on
/// Linux. A missing program is reported by name with the package that
/// provides it. On Windows they call Win32, and `PowerShell` lists the Start
/// menu.
///
/// The cameras go through `AVFoundation` on macOS and `WinRT` on Windows; Linux
/// lists its video devices and takes the photo with `ffmpeg`. The first photo
/// asks the person to allow the camera where the system does (macOS, and
/// Windows' privacy settings).
///
/// A timer runs in the system's Clock application on macOS when the host
/// names the person's shortcut that starts one
/// ([`LocalDesktop::with_timer_shortcut`]); otherwise this application runs it
/// and shows a notification when it ends, while the desktop is not dropped.
#[derive(Clone, Debug, Default)]
pub struct LocalDesktop {
    limits: DesktopLimits,
    timer_shortcut: Option<String>,
    timers: Arc<Timers>,
}

impl LocalDesktop {
    /// Use the session the host runs in, with the default limits.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set positive host-owned limits.
    ///
    /// # Errors
    /// Refuses a zero limit and a deadline over one hour.
    pub fn with_limits(mut self, limits: DesktopLimits) -> Result<Self, ToolError> {
        if [
            limits.max_text_bytes,
            limits.max_edge,
            limits.max_image_bytes,
            limits.timeout_ms,
        ]
        .contains(&0)
            || limits.timeout_ms > 3_600_000
        {
            return Err(ToolError::InvalidInput(
                "desktop limits must be positive, with a deadline of at most one hour".into(),
            ));
        }
        self.limits = limits;
        Ok(self)
    }

    /// Start timers on macOS with the person's shortcut named
    /// `timer_shortcut`, which receives the length in seconds as text and
    /// starts a Clock timer. The desktop guide says how to create it. Other
    /// systems ignore it.
    ///
    /// # Errors
    /// Refuses an empty name.
    pub fn with_timer_shortcut(
        mut self,
        timer_shortcut: impl Into<String>,
    ) -> Result<Self, ToolError> {
        let timer_shortcut = timer_shortcut.into();
        if timer_shortcut.trim().is_empty() {
            return Err(ToolError::InvalidInput(
                "the timer shortcut's name is empty".into(),
            ));
        }
        self.timer_shortcut = Some(timer_shortcut);
        Ok(self)
    }

    fn deadline(&self) -> Instant {
        Instant::now()
            + Duration::from_millis(u64::try_from(self.limits.timeout_ms).unwrap_or(u64::MAX))
    }

    fn check_text(&self, text: &str) -> Result<(), ToolError> {
        if text.len() > self.limits.max_text_bytes {
            return Err(ToolError::LimitExceeded(format!(
                "the text is {} bytes, over the {}-byte limit",
                text.len(),
                self.limits.max_text_bytes
            )));
        }
        Ok(())
    }

    async fn write(
        &self,
        text: &str,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<(), ToolError> {
        match session_for("clipboard_write")? {
            Session::MacOs => macos::write_clipboard(text, deadline, cancel).await,
            linux @ (Session::X11 | Session::Wayland) => {
                linux::write_clipboard(linux, text, deadline, cancel).await
            }
            #[cfg(windows)]
            Session::Windows => crate::win::write_clipboard(text).await,
        }
    }

    async fn applications(
        &self,
        tool: &str,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<Vec<App>, ToolError> {
        let session = session_for(tool)?;
        #[cfg(windows)]
        if session == Session::Windows {
            return crate::win::applications(deadline, cancel).await;
        }
        let _ = (deadline, cancel);
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let data_home = std::env::var("XDG_DATA_HOME").ok();
        let data_dirs = std::env::var("XDG_DATA_DIRS").ok();
        blocking(move || match session {
            Session::MacOs => apps::macos_apps(home.as_deref()),
            Session::X11 | Session::Wayland => {
                apps::linux_apps(data_home.as_deref(), data_dirs.as_deref(), home.as_deref())
            }
            #[cfg(windows)]
            Session::Windows => Vec::new(),
        })
        .await
    }
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ToolError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| ToolError::Io {
            operation: "complete a desktop task",
            source: std::io::Error::other(error),
        })
}

fn clipboard_text(ran: Ran) -> (String, bool) {
    whole_text(ran.stdout, ran.stdout_truncated)
}

/// Text cut at a byte limit, without the character the cut split.
fn whole_text(mut bytes: Vec<u8>, mut truncated: bool) -> (String, bool) {
    if let Err(error) = std::str::from_utf8(&bytes)
        && error.error_len().is_none()
    {
        // The byte limit cut a character in two: keep the whole ones.
        bytes.truncate(error.valid_up_to());
        truncated = true;
    }
    (String::from_utf8_lossy(&bytes).into_owned(), truncated)
}

fn check(cancel: &CancellationToken, deadline: Instant) -> Result<(), ToolError> {
    if cancel.is_cancelled() {
        Err(ToolError::Cancelled)
    } else if Instant::now() >= deadline {
        Err(ToolError::LimitExceeded(
            "the desktop call did not finish before the deadline".into(),
        ))
    } else {
        Ok(())
    }
}

impl DesktopBackend for LocalDesktop {
    fn is_available(&self) -> bool {
        Platform::current().serves_anything()
    }

    fn supports(&self, tool: &str) -> bool {
        Platform::current().check(tool).is_ok()
    }

    fn capture_screen<'a>(
        &'a self,
        arguments: ScreenCaptureInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ScreenCaptureResult> {
        Box::pin(async move {
            let platform = platform_for("screen_capture")?;
            let session = platform.session()?;
            let deadline = self.deadline();
            let folder = blocking(|| {
                tempfile::Builder::new()
                    .prefix("roomkit-capture-")
                    .tempdir()
            })
            .await?
            .map_err(|source| ToolError::Io {
                operation: "create a folder for the capture",
                source,
            })?;
            let file = folder.path().join("capture.png");
            let target = arguments.target;
            let shot = match (platform, session) {
                (Platform::PortalWayland(desktop), _) => {
                    portal_capture(desktop, target, &file, deadline, cancel).await?;
                    Shot::default()
                }
                (_, Session::MacOs) => macos::capture(target, &file, deadline, cancel).await?,
                (_, linux @ (Session::X11 | Session::Wayland)) => {
                    linux::capture(linux, target, &file, deadline, cancel).await?
                }
                #[cfg(windows)]
                (_, Session::Windows) => crate::win::capture(target, &file).await?,
            };
            check(cancel, deadline)?;
            let limits = self.limits;
            let prepared = blocking(move || {
                let size = std::fs::metadata(&file)
                    .map_err(|source| ToolError::Io {
                        operation: "read the capture",
                        source,
                    })?
                    .len();
                if size > MAX_CAPTURE_BYTES as u64 {
                    return Err(ToolError::LimitExceeded(
                        "the capture file is too large".into(),
                    ));
                }
                let bytes = std::fs::read(&file).map_err(|source| ToolError::Io {
                    operation: "read the capture",
                    source,
                })?;
                drop(folder);
                capture::prepare(&bytes, Encoding::Png, &limits)
            })
            .await??;
            check(cancel, deadline)?;
            let what = match (&target, &shot.application) {
                (ScreenCaptureTarget::Screen, _) => "the main display".to_owned(),
                (ScreenCaptureTarget::Window, Some(application)) => {
                    format!("the frontmost window of {application}")
                }
                (ScreenCaptureTarget::Window, None) => "the frontmost window".to_owned(),
            };
            let title = shot
                .title
                .as_ref()
                .map(|title| format!(" (\"{title}\")"))
                .unwrap_or_default();
            let mut text = format!(
                "Captured {what}{title}, {}x{} pixels.\n",
                prepared.width, prepared.height
            );
            append_facts(
                &mut text,
                [(
                    "resized_from",
                    prepared.resized.then(|| {
                        format!("{}x{}", prepared.original_width, prepared.original_height)
                    }),
                )],
            );
            Ok(Output::new(
                ScreenCaptureResult {
                    target,
                    application: shot.application,
                    title: shot.title,
                    original_width: prepared.original_width,
                    original_height: prepared.original_height,
                    width: prepared.width,
                    height: prepared.height,
                    resized: prepared.resized,
                    image: prepared.image,
                },
                text,
            ))
        })
    }

    fn list_cameras<'a>(
        &'a self,
        _arguments: CameraListInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, CameraListResult> {
        Box::pin(async move {
            let platform = platform_for("camera_list")?;
            let cameras = camera::list(platform, self.deadline(), cancel).await?;
            let mut text = String::new();
            for found in &cameras {
                // Two cameras of one name are told apart by their ids.
                let shared = cameras
                    .iter()
                    .filter(|other| other.name == found.name)
                    .count()
                    > 1;
                text.push_str(&found.name);
                if shared {
                    text.push_str(" [id ");
                    text.push_str(&found.id);
                    text.push(']');
                }
                if found.default {
                    text.push_str(" (default)");
                }
                text.push('\n');
            }
            if cameras.is_empty() {
                text.push_str("No camera is connected to this computer.\n");
            }
            Ok(Output::new(CameraListResult { cameras }, text))
        })
    }

    fn capture_camera<'a>(
        &'a self,
        arguments: CameraCaptureInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, CameraCaptureResult> {
        Box::pin(async move {
            let platform = platform_for("camera_capture")?;
            let deadline = self.deadline();
            let photo =
                camera::photo(platform, arguments.camera.as_deref(), deadline, cancel).await?;
            check(cancel, deadline)?;
            let limits = self.limits;
            let picture = photo.picture;
            let prepared = blocking(move || match picture {
                Picture::Encoded(bytes) => capture::prepare(&bytes, Encoding::Jpeg, &limits),
                Picture::Pixels(pixels) => {
                    capture::prepare_pixels(&pixels, Encoding::Jpeg, &limits)
                }
            })
            .await??;
            check(cancel, deadline)?;
            let mut text = format!(
                "Took a photo with {}, {}x{} pixels.\n",
                photo.camera, prepared.width, prepared.height
            );
            append_facts(
                &mut text,
                [(
                    "resized_from",
                    prepared.resized.then(|| {
                        format!("{}x{}", prepared.original_width, prepared.original_height)
                    }),
                )],
            );
            Ok(Output::new(
                CameraCaptureResult {
                    camera: photo.camera,
                    original_width: prepared.original_width,
                    original_height: prepared.original_height,
                    width: prepared.width,
                    height: prepared.height,
                    resized: prepared.resized,
                    image: prepared.image,
                },
                text,
            ))
        })
    }

    fn read_clipboard<'a>(
        &'a self,
        _arguments: ClipboardReadInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ClipboardReadResult> {
        Box::pin(async move {
            let session = session_for("clipboard_read")?;
            let deadline = self.deadline();
            let max = self.limits.max_text_bytes;
            let ran = match session {
                Session::MacOs => macos::read_clipboard(max, deadline, cancel).await?,
                linux @ (Session::X11 | Session::Wayland) => {
                    linux::read_clipboard(linux, Board::Clipboard, max, deadline, cancel).await?
                }
                #[cfg(windows)]
                Session::Windows => crate::win::read_clipboard(max).await?,
            };
            let (clipboard, truncated) = clipboard_text(ran);
            let mut text = if clipboard.is_empty() {
                "The clipboard holds no text.\n".to_owned()
            } else {
                format!("{clipboard}\n")
            };
            append_facts(
                &mut text,
                [("truncated", truncated.then(|| "true".to_owned()))],
            );
            Ok(Output::new(
                ClipboardReadResult {
                    text: clipboard,
                    truncated,
                },
                text,
            ))
        })
    }

    fn write_clipboard<'a>(
        &'a self,
        arguments: ClipboardWriteInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ClipboardWriteResult> {
        Box::pin(async move {
            platform_for("clipboard_write")?;
            self.check_text(&arguments.text)?;
            let deadline = self.deadline();
            self.write(&arguments.text, deadline, cancel).await?;
            let chars = arguments.text.chars().count();
            Ok(Output::new(
                ClipboardWriteResult { chars },
                format!("Copied {chars} characters to the clipboard."),
            ))
        })
    }

    fn paste<'a>(
        &'a self,
        arguments: ClipboardPasteInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ClipboardPasteResult> {
        Box::pin(async move {
            let platform = platform_for("clipboard_paste")?;
            let session = platform.session()?;
            self.check_text(&arguments.text)?;
            let deadline = self.deadline();
            self.write(&arguments.text, deadline, cancel).await?;
            // The text is on the clipboard from here: a failure says so, and a
            // timeout is not retried, since the keystroke may have landed.
            let keys = match (platform, session) {
                (Platform::PortalWayland(desktop), _) => {
                    portal_paste(desktop, deadline, cancel).await
                }
                (_, Session::MacOs) => macos::press_paste(deadline, cancel).await,
                (_, linux @ (Session::X11 | Session::Wayland)) => {
                    linux::press_paste(linux, deadline, cancel).await
                }
                #[cfg(windows)]
                (_, Session::Windows) => crate::win::press_paste().await,
            }
            .map_err(|error| {
                if matches!(error, ToolError::LimitExceeded(_)) {
                    ToolError::LimitExceeded(
                        "The paste keystroke was not confirmed before the deadline. The text is on the clipboard and may already be pasted.".into(),
                    )
                } else {
                    error
                }
            })?;
            let chars = arguments.text.chars().count();
            Ok(Output::new(
                ClipboardPasteResult {
                    chars,
                    keys: keys.to_owned(),
                },
                format!("Pasted {chars} characters into the focused window ({keys})."),
            ))
        })
    }

    fn active_window<'a>(
        &'a self,
        _arguments: ActiveWindowInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ActiveWindowResult> {
        Box::pin(async move {
            let session = session_for("active_window")?;
            let deadline = self.deadline();
            let window = match session {
                Session::MacOs => macos::active_window(deadline, cancel).await?,
                Session::X11 => linux::focused_window(deadline, cancel).await?,
                Session::Wayland => {
                    // Refused by the platform check above.
                    return Err(ToolError::UnsupportedResource(
                        "active_window is not supported under Wayland.".into(),
                    ));
                }
                #[cfg(windows)]
                Session::Windows => crate::win::active_window().await?,
            };
            let text = match (&window.application, &window.title) {
                (None, None) => {
                    "No window is in front besides this application's own.\n".to_owned()
                }
                (Some(application), Some(title)) => format!("{application}: \"{title}\"\n"),
                (Some(application), None) => format!("{application}\n"),
                (None, Some(title)) => format!("\"{title}\"\n"),
            };
            let mut text = text;
            append_facts(&mut text, [("url", window.url.clone())]);
            Ok(Output::new(window, text))
        })
    }

    fn selected_text<'a>(
        &'a self,
        _arguments: SelectedTextInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, SelectedTextResult> {
        Box::pin(async move {
            let session = session_for("selected_text")?;
            let deadline = self.deadline();
            let max = self.limits.max_text_bytes;
            let (selected, truncated, copied, application) = match session {
                Session::MacOs => {
                    let Selected {
                        way,
                        application,
                        text,
                        truncated,
                    } = macos::selected_text(max, deadline, cancel).await?;
                    let (text, truncated) = whole_text(text, truncated);
                    (text, truncated, way == Selection::Copied, application)
                }
                linux @ (Session::X11 | Session::Wayland) => {
                    // The primary selection may belong to a window that no
                    // longer has the focus: its application is not named.
                    let ran = linux::read_clipboard(linux, Board::Selection, max, deadline, cancel)
                        .await?;
                    let (text, truncated) = clipboard_text(ran);
                    (text, truncated, false, None)
                }
                #[cfg(windows)]
                Session::Windows => {
                    let Selected {
                        way,
                        application,
                        text,
                        truncated,
                    } = crate::win::selected_text(max).await?;
                    let (text, truncated) = whole_text(text, truncated);
                    (text, truncated, way == Selection::Copied, application)
                }
            };
            let mut text = match (selected.is_empty(), &application) {
                (true, Some(application)) => format!("No text is selected in {application}.\n"),
                (true, None) => "No text is selected.\n".to_owned(),
                (false, _) => format!("{selected}\n"),
            };
            let named = (!selected.is_empty())
                .then(|| application.clone())
                .flatten();
            append_facts(
                &mut text,
                [
                    ("application", named),
                    ("truncated", truncated.then(|| "true".to_owned())),
                    ("copied_to_clipboard", copied.then(|| "true".to_owned())),
                ],
            );
            Ok(Output::new(
                SelectedTextResult {
                    text: selected,
                    truncated,
                    copied,
                    application,
                },
                text,
            ))
        })
    }

    fn audio_volume<'a>(
        &'a self,
        arguments: AudioVolumeInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, AudioVolumeResult> {
        Box::pin(async move {
            let platform = platform_for("audio_volume")?;
            let deadline = self.deadline();
            let (level, muted) = match platform {
                Platform::MacOs => {
                    macos::audio_volume(arguments.level, arguments.muted, deadline, cancel).await?
                }
                #[cfg(windows)]
                Platform::Windows => {
                    crate::win::audio_volume(arguments.level, arguments.muted).await?
                }
                #[cfg(not(windows))]
                Platform::Windows => return Err(windows_only()),
                Platform::X11
                | Platform::Wayland
                | Platform::PortalWayland(_)
                | Platform::NoDisplay
                | Platform::Other(_) => {
                    linux::audio_volume(arguments.level, arguments.muted, deadline, cancel).await?
                }
            };
            let changed = arguments.level.is_some() || arguments.muted.is_some();
            let state = if muted { ", muted" } else { "" };
            let text = if changed {
                format!("The volume is now {level}%{state}.")
            } else {
                format!("The volume is {level}%{state}.")
            };
            Ok(Output::new(AudioVolumeResult { level, muted }, text))
        })
    }

    fn control_media<'a>(
        &'a self,
        arguments: MediaControlInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, MediaControlResult> {
        Box::pin(async move {
            let platform = platform_for("media_control")?;
            let deadline = self.deadline();
            let action = arguments.action;
            match platform {
                Platform::MacOs => macos::control_media(action, deadline, cancel).await?,
                #[cfg(windows)]
                Platform::Windows => crate::win::control_media(action).await?,
                #[cfg(not(windows))]
                Platform::Windows => return Err(windows_only()),
                Platform::X11
                | Platform::Wayland
                | Platform::PortalWayland(_)
                | Platform::NoDisplay
                | Platform::Other(_) => linux::control_media(action, deadline, cancel).await?,
            }
            let key = match action {
                MediaAction::PlayPause => "play/pause",
                MediaAction::Next => "next track",
                MediaAction::Previous => "previous track",
            };
            Ok(Output::new(
                MediaControlResult { action },
                format!("Pressed the {key} media key."),
            ))
        })
    }

    fn start_timer<'a>(
        &'a self,
        arguments: TimerStartInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, TimerStartResult> {
        Box::pin(async move {
            let session = session_for("timer_start")?;
            let seconds = arguments.seconds;
            let label = arguments
                .label
                .map(|label| label.trim().to_owned())
                .filter(|label| !label.is_empty());
            let length = timer::clock(seconds);
            let shortcut = self
                .timer_shortcut
                .as_ref()
                .filter(|_| session == Session::MacOs);
            let (runs_in, id) = if let Some(name) = shortcut {
                let deadline = self.deadline();
                let folder = blocking(move || {
                    let folder = tempfile::Builder::new()
                        .prefix("roomkit-timer-")
                        .tempdir()?;
                    std::fs::write(folder.path().join("seconds.txt"), seconds.to_string())?;
                    Ok::<_, std::io::Error>(folder)
                })
                .await?
                .map_err(|source| ToolError::Io {
                    operation: "write the timer's length for the shortcut",
                    source,
                })?;
                let input = folder.path().join("seconds.txt");
                macos::run_shortcut(name, &input, deadline, cancel).await?;
                (TimerClock::System, None)
            } else {
                // The notification comes when nobody waits for an error:
                // its program is checked now.
                let linux = matches!(session, Session::X11 | Session::Wayland);
                if linux && !helper::installed("notify-send") {
                    return Err(ToolError::UnsupportedResource(helper::missing_helper(
                        "notify-send",
                    )));
                }
                let within = Duration::from_millis(
                    u64::try_from(self.limits.timeout_ms).unwrap_or(u64::MAX),
                );
                let id = self.timers.start(
                    seconds,
                    format!("⏱ {length}"),
                    label.clone(),
                    session,
                    within,
                )?;
                (TimerClock::Host, Some(id))
            };
            let what = label
                .as_ref()
                .map(|label| format!(" ({label})"))
                .unwrap_or_default();
            let mut text = match runs_in {
                TimerClock::System => format!("Started a {length} timer{what} in the Clock app.\n"),
                TimerClock::Host => format!(
                    "Started a {length} timer{what}. A notification shows when it ends, while this application runs.\n"
                ),
            };
            append_facts(&mut text, [("id", id.map(|id| id.to_string()))]);
            Ok(Output::new(
                TimerStartResult {
                    seconds,
                    label,
                    runs_in,
                    id,
                },
                text,
            ))
        })
    }

    fn list_timers<'a>(
        &'a self,
        _arguments: TimerListInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, TimerListResult> {
        Box::pin(async move {
            let session = session_for("timer_list")?;
            let timers = self.timers.list();
            let mut text = if timers.is_empty() {
                "No timer of this application is running.\n".to_owned()
            } else {
                timers
                    .iter()
                    .map(|info| timer::describe(info) + "\n")
                    .collect()
            };
            if session == Session::MacOs && self.timer_shortcut.is_some() {
                text.push_str(
                    "Timers in the Clock app are not listed: the person sees them there.\n",
                );
            }
            Ok(Output::new(TimerListResult { timers }, text))
        })
    }

    fn cancel_timer<'a>(
        &'a self,
        arguments: TimerCancelInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, TimerCancelResult> {
        Box::pin(async move {
            let session = session_for("timer_cancel")?;
            let clock = session == Session::MacOs && self.timer_shortcut.is_some();
            let cancelled = match self.timers.cancel(arguments.id) {
                Err(ToolError::InvalidInput(message)) if clock => {
                    return Err(ToolError::InvalidInput(format!(
                        "{message} A timer in the Clock app is cancelled there by the person."
                    )));
                }
                done => done?,
            };
            let text = format!("Cancelled timer {}.", timer::describe(&cancelled));
            Ok(Output::new(TimerCancelResult { cancelled }, text))
        })
    }

    fn list_applications<'a>(
        &'a self,
        _arguments: AppListInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, AppListResult> {
        Box::pin(async move {
            let found = self
                .applications("app_list", self.deadline(), cancel)
                .await?;
            if cancel.is_cancelled() {
                return Err(ToolError::Cancelled);
            }
            let truncated = found.len() > MAX_LISTED;
            let applications: Vec<String> = found
                .into_iter()
                .take(MAX_LISTED)
                .map(|app| app.name)
                .collect();
            let mut text = if applications.is_empty() {
                "No installed application was found.\n".to_owned()
            } else {
                applications.join("\n") + "\n"
            };
            append_facts(
                &mut text,
                [("truncated", truncated.then(|| "true".to_owned()))],
            );
            Ok(Output::new(
                AppListResult {
                    applications,
                    truncated,
                },
                text,
            ))
        })
    }

    fn open_application<'a>(
        &'a self,
        arguments: AppOpenInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, AppOpenResult> {
        Box::pin(async move {
            let session = session_for("app_open")?;
            let deadline = self.deadline();
            let app = match arguments.application.as_deref() {
                Some(requested) => {
                    let found = self.applications("app_open", deadline, cancel).await?;
                    Some(apps::resolve(&found, requested)?.clone())
                }
                None => None,
            };
            check(cancel, deadline)?;
            let url = arguments.url.as_deref();
            match (session, app.as_ref().map(|app| &app.launch)) {
                (Session::MacOs, Some(Launch::Bundle(bundle))) => {
                    macos::open(Some(bundle), url, deadline, cancel).await?;
                }
                (Session::MacOs, None) => macos::open(None, url, deadline, cancel).await?,
                (Session::X11 | Session::Wayland, Some(Launch::Desktop { id, path })) => {
                    linux::open(Some((id, path)), url, deadline, cancel).await?;
                }
                (Session::X11 | Session::Wayland, None) => {
                    linux::open(None, url, deadline, cancel).await?;
                }
                #[cfg(windows)]
                (Session::Windows, Some(Launch::StartApp(id))) => {
                    crate::win::open(Some(id), url).await?;
                }
                #[cfg(windows)]
                (Session::Windows, None) => crate::win::open(None, url).await?,
                (_, Some(_)) => {
                    return Err(ToolError::UnsupportedResource(
                        "this application cannot be started on this desktop".into(),
                    ));
                }
            }
            let name = app.map(|app| app.name);
            let text = match (&name, url) {
                (Some(name), Some(url)) => format!("Opened {url} in {name}."),
                (Some(name), None) => format!("Opened {name}."),
                (None, Some(url)) => format!("Opened {url} in its default application."),
                (None, None) => "Nothing was opened.".to_owned(),
            };
            Ok(Output::new(
                AppOpenResult {
                    application: name,
                    url: arguments.url,
                },
                text,
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(stdout: &[u8], truncated: bool) -> Ran {
        Ran {
            status: None,
            stdout: stdout.to_vec(),
            stdout_truncated: truncated,
            stderr: String::new(),
        }
    }

    #[test]
    fn a_character_cut_by_the_limit_is_dropped_and_reported() {
        let cut = "déjà".as_bytes();
        let (text, truncated) = clipboard_text(ran(&cut[..cut.len() - 1], false));
        assert_eq!((text.as_str(), truncated), ("déj", true));
        let (text, truncated) = clipboard_text(ran("déjà".as_bytes(), false));
        assert_eq!((text.as_str(), truncated), ("déjà", false));
    }

    #[test]
    fn limits_must_be_positive_and_bounded() {
        let zero = DesktopLimits {
            max_edge: 0,
            ..DesktopLimits::default()
        };
        assert!(LocalDesktop::new().with_limits(zero).is_err());
        let long = DesktopLimits {
            timeout_ms: 3_600_001,
            ..DesktopLimits::default()
        };
        assert!(LocalDesktop::new().with_limits(long).is_err());
        assert!(
            LocalDesktop::new()
                .with_limits(DesktopLimits::default())
                .is_ok()
        );
    }
}
