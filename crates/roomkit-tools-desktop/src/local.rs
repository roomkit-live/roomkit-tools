//! The desktop of the host's own session, through the system's helper programs.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use roomkit_tools_core::{Output, ToolError, append_facts};
use tokio_util::sync::CancellationToken;

use crate::apps::{self, App, Launch};
use crate::capture::{self, MAX_CAPTURE_BYTES};
use crate::helper::Ran;
use crate::{
    AppListInput, AppListResult, AppOpenInput, AppOpenResult, ClipboardPasteInput,
    ClipboardPasteResult, ClipboardReadInput, ClipboardReadResult, ClipboardWriteInput,
    ClipboardWriteResult, DesktopBackend, DesktopFuture, DesktopLimits, ScreenCaptureInput,
    ScreenCaptureResult, ScreenCaptureTarget, linux, macos,
};

/// Applications returned by one listing.
const MAX_LISTED: usize = 1000;

/// The kind of graphical session the host runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Session {
    MacOs,
    X11,
    Wayland,
}

/// What a capture showed, besides its pixels.
#[derive(Debug, Default)]
pub(crate) struct Shot {
    pub application: Option<String>,
    pub title: Option<String>,
}

fn session() -> Result<Session, ToolError> {
    if cfg!(target_os = "macos") {
        return Ok(Session::MacOs);
    }
    if cfg!(all(unix, not(target_os = "macos"))) {
        let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        if set("WAYLAND_DISPLAY") {
            return Ok(Session::Wayland);
        }
        if set("DISPLAY") {
            return Ok(Session::X11);
        }
        return Err(ToolError::UnsupportedResource(
            "No graphical session: neither WAYLAND_DISPLAY nor DISPLAY is set.".into(),
        ));
    }
    Err(ToolError::UnsupportedResource(
        "The local desktop supports macOS and Linux; this system is not supported yet.".into(),
    ))
}

/// The host's own desktop: macOS, or a Linux X11 or Wayland session.
///
/// Every call runs the system's helper programs with the host's environment:
/// `pbcopy`, `pbpaste`, `osascript`, `screencapture` and `open` on macOS;
/// `xclip`, `xdotool`, `xprop` and `maim` or `import` on X11; `wl-copy`,
/// `wl-paste`, `wtype` and `grim` on Wayland; `gtk-launch` or `gio`, and
/// `xdg-open`, on Linux. A missing program is
/// reported by name with the package that provides it.
#[derive(Clone, Debug, Default)]
pub struct LocalDesktop {
    limits: DesktopLimits,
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
        match session()? {
            Session::MacOs => macos::write_clipboard(text, deadline, cancel).await,
            linux @ (Session::X11 | Session::Wayland) => {
                linux::write_clipboard(linux, text, deadline, cancel).await
            }
        }
    }

    async fn applications(&self) -> Result<Vec<App>, ToolError> {
        let session = session()?;
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let data_home = std::env::var("XDG_DATA_HOME").ok();
        let data_dirs = std::env::var("XDG_DATA_DIRS").ok();
        blocking(move || match session {
            Session::MacOs => apps::macos_apps(home.as_deref()),
            Session::X11 | Session::Wayland => {
                apps::linux_apps(data_home.as_deref(), data_dirs.as_deref(), home.as_deref())
            }
        })
        .await
    }
}

async fn blocking<T: Send + 'static>(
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
    let mut bytes = ran.stdout;
    let mut truncated = ran.stdout_truncated;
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
        session().is_ok()
    }

    fn capture_screen<'a>(
        &'a self,
        arguments: ScreenCaptureInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ScreenCaptureResult> {
        Box::pin(async move {
            let deadline = self.deadline();
            let session = session()?;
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
            let shot = match session {
                Session::MacOs => macos::capture(target, &file, deadline, cancel).await?,
                linux @ (Session::X11 | Session::Wayland) => {
                    linux::capture(linux, target, &file, deadline, cancel).await?
                }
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
                capture::prepare(&bytes, &limits)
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

    fn read_clipboard<'a>(
        &'a self,
        _arguments: ClipboardReadInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ClipboardReadResult> {
        Box::pin(async move {
            let deadline = self.deadline();
            let max = self.limits.max_text_bytes;
            let ran = match session()? {
                Session::MacOs => macos::read_clipboard(max, deadline, cancel).await?,
                linux @ (Session::X11 | Session::Wayland) => {
                    linux::read_clipboard(linux, max, deadline, cancel).await?
                }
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
            self.check_text(&arguments.text)?;
            let deadline = self.deadline();
            let session = session()?;
            self.write(&arguments.text, deadline, cancel).await?;
            // The text is on the clipboard from here: a failure says so, and a
            // timeout is not retried, since the keystroke may have landed.
            let keys = match session {
                Session::MacOs => macos::press_paste(deadline, cancel).await,
                linux @ (Session::X11 | Session::Wayland) => {
                    linux::press_paste(linux, deadline, cancel).await
                }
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

    fn list_applications<'a>(
        &'a self,
        _arguments: AppListInput,
        cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, AppListResult> {
        Box::pin(async move {
            let found = self.applications().await?;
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
            let deadline = self.deadline();
            let session = session()?;
            let app = match arguments.application.as_deref() {
                Some(requested) => {
                    let found = self.applications().await?;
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
