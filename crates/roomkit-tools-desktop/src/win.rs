//! Windows: its desktop through Win32 on a blocking thread, and its Start
//! menu through `PowerShell`'s `Get-StartApps`.

use std::path::Path;
use std::time::Instant;

use roomkit_tools_core::ToolError;
use tokio_util::sync::CancellationToken;

use crate::apps::{self, App};
use crate::helper::{Capture, Helper, Ran};
use crate::local::{Shot, blocking};
use crate::macos::Selected;
use crate::types::{ActiveWindowResult, MediaAction, ScreenCaptureTarget};
use crate::win32;

/// Bytes of the Start menu's listing read.
const MAX_LISTING_BYTES: usize = 1024 * 1024;

pub(crate) async fn read_clipboard(max_bytes: usize) -> Result<Ran, ToolError> {
    let (stdout, stdout_truncated) = blocking(move || win32::read_clipboard(max_bytes)).await??;
    Ok(Ran {
        status: None,
        stdout,
        stdout_truncated,
        stderr: String::new(),
    })
}

pub(crate) async fn write_clipboard(text: &str) -> Result<(), ToolError> {
    let text = text.to_owned();
    blocking(move || win32::write_clipboard(&text)).await?
}

pub(crate) async fn press_paste() -> Result<&'static str, ToolError> {
    blocking(win32::press_paste).await?
}

pub(crate) async fn capture(target: ScreenCaptureTarget, file: &Path) -> Result<Shot, ToolError> {
    let file = file.to_owned();
    blocking(move || win32::capture(target, &file)).await?
}

pub(crate) async fn active_window() -> Result<ActiveWindowResult, ToolError> {
    let (application, title) = blocking(win32::active_window).await?;
    Ok(ActiveWindowResult {
        application,
        title,
        url: None,
    })
}

pub(crate) async fn selected_text(max_bytes: usize) -> Result<Selected, ToolError> {
    blocking(move || win32::selected_text(max_bytes)).await?
}

pub(crate) async fn audio_volume(
    level: Option<u8>,
    muted: Option<bool>,
) -> Result<(u8, bool), ToolError> {
    blocking(move || win32::audio_volume(level, muted)).await?
}

pub(crate) async fn control_media(action: MediaAction) -> Result<(), ToolError> {
    blocking(move || win32::control_media(action)).await?
}

pub(crate) async fn notify(title: &str, message: &str) -> Result<(), ToolError> {
    let (title, message) = (title.to_owned(), message.to_owned());
    blocking(move || win32::notify(&title, &message)).await?
}

/// Open a Start menu application by its ID, a URL in it, or a URL in its
/// default application.
pub(crate) async fn open(app_id: Option<&str>, url: Option<&str>) -> Result<(), ToolError> {
    let (file, parameters) = match (app_id, url) {
        (Some(id), url) => (format!(r"shell:AppsFolder\{id}"), url.map(str::to_owned)),
        (None, Some(url)) => (url.to_owned(), None),
        (None, None) => return Ok(()),
    };
    blocking(move || win32::open(&file, parameters.as_deref())).await?
}

/// The Start menu's applications, as `Get-StartApps` lists them.
pub(crate) async fn applications(
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Vec<App>, ToolError> {
    let ran = Helper::new(
        "powershell.exe",
        [
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::OutputEncoding = [Text.Encoding]::UTF8; Get-StartApps | ForEach-Object { $_.Name + [char]9 + $_.AppID }",
        ],
        Capture::Output(MAX_LISTING_BYTES),
    )
    .run(deadline, cancel)
    .await?;
    if !ran.success() {
        return Err(ToolError::UnsupportedResource(format!(
            "PowerShell could not list the Start menu's applications ({}).",
            ran.reason()
        )));
    }
    Ok(apps::windows_apps(&String::from_utf8_lossy(&ran.stdout)))
}
