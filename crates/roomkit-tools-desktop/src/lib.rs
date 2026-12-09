//! Simple desktop assistance for an agent working beside a person: look at the
//! screen, read and write the clipboard, paste where the person clicked, and
//! open applications and web pages.
//!
//! The person drives; each tool does one action when asked. These tools do not
//! filter what they see or copy: a capture shows whatever is on screen and the
//! clipboard may hold anything, so a person keeps secrets off the screen and
//! out of the clipboard before asking.
#![forbid(unsafe_code)]

mod apps;
mod capture;
mod helper;
mod linux;
mod local;
mod macos;
mod types;

pub use local::LocalDesktop;
pub use types::{
    AppListInput, AppListResult, AppOpenInput, AppOpenResult, ClipboardPasteInput,
    ClipboardPasteResult, ClipboardReadInput, ClipboardReadResult, ClipboardWriteInput,
    ClipboardWriteResult, DesktopLimits, ScreenCaptureInput, ScreenCaptureResult,
    ScreenCaptureTarget,
};

use roomkit_tools_core::{Definition, Output, ToolError};
use std::{fmt::Debug, future::Future, pin::Pin, sync::Arc};
use tokio_util::sync::CancellationToken;

/// An asynchronous desktop action.
pub type DesktopFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<Output<T>, ToolError>> + Send + 'a>>;

fn unsupported<'a, T: 'a>() -> DesktopFuture<'a, T> {
    Box::pin(async {
        Err(ToolError::UnsupportedResource(
            "This desktop does not support this action.".into(),
        ))
    })
}

/// A host-selected desktop. Implementations bound their results and honour
/// cancellation. Each action a desktop lacks reports an unsupported resource.
pub trait DesktopBackend: Debug + Send + Sync {
    /// Whether the host can offer this desktop. Discovery must not start a
    /// process or read the screen or the clipboard.
    fn is_available(&self) -> bool {
        true
    }

    /// Capture the frontmost window or the whole main display.
    fn capture_screen<'a>(
        &'a self,
        _arguments: ScreenCaptureInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ScreenCaptureResult> {
        unsupported()
    }

    /// Read the clipboard's text.
    fn read_clipboard<'a>(
        &'a self,
        _arguments: ClipboardReadInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ClipboardReadResult> {
        unsupported()
    }

    /// Replace the clipboard's content with text.
    fn write_clipboard<'a>(
        &'a self,
        _arguments: ClipboardWriteInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ClipboardWriteResult> {
        unsupported()
    }

    /// Put text on the clipboard and press the paste shortcut in the focused window.
    fn paste<'a>(
        &'a self,
        _arguments: ClipboardPasteInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ClipboardPasteResult> {
        unsupported()
    }

    /// List the installed applications.
    fn list_applications<'a>(
        &'a self,
        _arguments: AppListInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, AppListResult> {
        unsupported()
    }

    /// Open an installed application, a URL, or a URL in an application.
    fn open_application<'a>(
        &'a self,
        _arguments: AppOpenInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, AppOpenResult> {
        unsupported()
    }
}

/// Look at what the person sees: the frontmost window or the main display.
#[derive(Clone, Debug)]
pub struct ScreenCaptureTool {
    backend: Arc<dyn DesktopBackend>,
}

impl ScreenCaptureTool {
    /// Use the desktop selected by the host.
    pub fn new(backend: Arc<dyn DesktopBackend>) -> Self {
        Self { backend }
    }

    /// The model-facing contract.
    pub fn definition() -> Definition {
        Definition::new::<ScreenCaptureInput, ScreenCaptureResult>(
            "screen_capture",
            "Look at the person's screen: capture the frontmost window (not this assistant's own), or the whole main display with target=\"screen\". Use it when the person asks you to look at what they see.",
        )
    }

    /// Capture and prepare the pixels.
    ///
    /// # Errors
    /// Reports a missing permission or helper program, cancellation, the deadline and limits.
    pub async fn call(
        &self,
        arguments: ScreenCaptureInput,
        cancel: &CancellationToken,
    ) -> Result<Output<ScreenCaptureResult>, ToolError> {
        self.backend.capture_screen(arguments, cancel).await
    }
}

/// Read the text the person copied.
#[derive(Clone, Debug)]
pub struct ClipboardReadTool {
    backend: Arc<dyn DesktopBackend>,
}

impl ClipboardReadTool {
    /// Use the desktop selected by the host.
    pub fn new(backend: Arc<dyn DesktopBackend>) -> Self {
        Self { backend }
    }

    /// The model-facing contract.
    pub fn definition() -> Definition {
        Definition::new::<ClipboardReadInput, ClipboardReadResult>(
            "clipboard_read",
            "Read the text the person copied to the clipboard.",
        )
    }

    /// Read the clipboard's text within the host's byte limit.
    ///
    /// # Errors
    /// Reports a missing helper program, cancellation and the deadline.
    pub async fn call(
        &self,
        arguments: ClipboardReadInput,
        cancel: &CancellationToken,
    ) -> Result<Output<ClipboardReadResult>, ToolError> {
        self.backend.read_clipboard(arguments, cancel).await
    }
}

/// Put text on the clipboard for the person to paste.
#[derive(Clone, Debug)]
pub struct ClipboardWriteTool {
    backend: Arc<dyn DesktopBackend>,
}

impl ClipboardWriteTool {
    /// Use the desktop selected by the host.
    pub fn new(backend: Arc<dyn DesktopBackend>) -> Self {
        Self { backend }
    }

    /// The model-facing contract.
    pub fn definition() -> Definition {
        Definition::new::<ClipboardWriteInput, ClipboardWriteResult>(
            "clipboard_write",
            "Put text on the clipboard for the person to paste themselves.",
        )
    }

    /// Replace the clipboard's content.
    ///
    /// # Errors
    /// Refuses empty text; reports the byte limit, a missing helper program and the deadline.
    pub async fn call(
        &self,
        arguments: ClipboardWriteInput,
        cancel: &CancellationToken,
    ) -> Result<Output<ClipboardWriteResult>, ToolError> {
        if arguments.text.is_empty() {
            return Err(ToolError::InvalidInput("The text to copy is empty.".into()));
        }
        self.backend.write_clipboard(arguments, cancel).await
    }
}

/// Paste text where the person put the keyboard focus.
#[derive(Clone, Debug)]
pub struct ClipboardPasteTool {
    backend: Arc<dyn DesktopBackend>,
}

impl ClipboardPasteTool {
    /// Use the desktop selected by the host.
    pub fn new(backend: Arc<dyn DesktopBackend>) -> Self {
        Self { backend }
    }

    /// The model-facing contract.
    pub fn definition() -> Definition {
        Definition::new::<ClipboardPasteInput, ClipboardPasteResult>(
            "clipboard_paste",
            "Paste text into the field that has the keyboard focus: the text goes on the clipboard and the paste shortcut is pressed. The person clicks where the text goes first; call it when they say to paste.",
        )
    }

    /// Copy the text, then press the paste shortcut.
    ///
    /// # Errors
    /// Refuses empty text; reports a refused keystroke (the text stays on the
    /// clipboard), a missing helper program, cancellation and the deadline.
    pub async fn call(
        &self,
        arguments: ClipboardPasteInput,
        cancel: &CancellationToken,
    ) -> Result<Output<ClipboardPasteResult>, ToolError> {
        if arguments.text.is_empty() {
            return Err(ToolError::InvalidInput(
                "The text to paste is empty.".into(),
            ));
        }
        self.backend.paste(arguments, cancel).await
    }
}

/// List the installed applications.
#[derive(Clone, Debug)]
pub struct AppListTool {
    backend: Arc<dyn DesktopBackend>,
}

impl AppListTool {
    /// Use the desktop selected by the host.
    pub fn new(backend: Arc<dyn DesktopBackend>) -> Self {
        Self { backend }
    }

    /// The model-facing contract.
    pub fn definition() -> Definition {
        Definition::new::<AppListInput, AppListResult>(
            "app_list",
            "List the applications installed on this computer, by the names app_open accepts.",
        )
    }

    /// Read the installed applications.
    ///
    /// # Errors
    /// Reports an unsupported desktop and cancellation.
    pub async fn call(
        &self,
        arguments: AppListInput,
        cancel: &CancellationToken,
    ) -> Result<Output<AppListResult>, ToolError> {
        self.backend.list_applications(arguments, cancel).await
    }
}

/// Open an application, a web page or a mail address.
#[derive(Clone, Debug)]
pub struct AppOpenTool {
    backend: Arc<dyn DesktopBackend>,
}

impl AppOpenTool {
    /// Use the desktop selected by the host.
    pub fn new(backend: Arc<dyn DesktopBackend>) -> Self {
        Self { backend }
    }

    /// The model-facing contract.
    pub fn definition() -> Definition {
        Definition::new::<AppOpenInput, AppOpenResult>(
            "app_open",
            "Open an installed application by name (\"Chrome\" finds Google Chrome), an http, https or mailto URL in its default application, or a URL in a named application.",
        )
    }

    /// Open what the arguments name.
    ///
    /// # Errors
    /// Refuses a call naming nothing, another URL scheme and an unknown or
    /// ambiguous application; reports a missing helper program and the deadline.
    pub async fn call(
        &self,
        arguments: AppOpenInput,
        cancel: &CancellationToken,
    ) -> Result<Output<AppOpenResult>, ToolError> {
        if arguments.application.is_none() && arguments.url.is_none() {
            return Err(ToolError::InvalidInput(
                "Name an application, a URL, or both.".into(),
            ));
        }
        if let Some(url) = &arguments.url {
            check_url(url)?;
        }
        self.backend.open_application(arguments, cancel).await
    }
}

/// Accept http and https URLs with a host, and mailto URLs.
fn check_url(text: &str) -> Result<(), ToolError> {
    let accepted = text.trim() == text
        && url::Url::parse(text).is_ok_and(|url| match url.scheme() {
            "http" | "https" => url.host_str().is_some_and(|host| !host.is_empty()),
            "mailto" => true,
            _ => false,
        });
    if accepted {
        Ok(())
    } else {
        Err(ToolError::InvalidInput(
            "Only http, https and mailto URLs can be opened.".into(),
        ))
    }
}

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Nothing;
    impl DesktopBackend for Nothing {}

    #[test]
    fn urls_are_limited_to_web_pages_and_mail() {
        assert!(check_url("https://www.linkedin.com/feed/").is_ok());
        assert!(check_url("mailto:someone@example.com").is_ok());
        for refused in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://",
            "chrome",
            " https://a.b",
        ] {
            assert!(check_url(refused).is_err(), "{refused}");
        }
    }

    #[tokio::test]
    async fn tools_check_their_arguments_before_the_desktop() {
        let backend: Arc<dyn DesktopBackend> = Arc::new(Nothing);
        let cancel = CancellationToken::new();
        let empty = ClipboardPasteTool::new(Arc::clone(&backend))
            .call(
                ClipboardPasteInput {
                    text: String::new(),
                },
                &cancel,
            )
            .await;
        assert!(matches!(empty, Err(ToolError::InvalidInput(_))));
        let nothing = AppOpenTool::new(Arc::clone(&backend))
            .call(AppOpenInput::default(), &cancel)
            .await;
        assert!(matches!(nothing, Err(ToolError::InvalidInput(_))));
        let unsupported = ClipboardReadTool::new(backend)
            .call(ClipboardReadInput {}, &cancel)
            .await;
        assert!(matches!(
            unsupported,
            Err(ToolError::UnsupportedResource(_))
        ));
    }

    #[test]
    fn definitions_name_the_tools() {
        let names: Vec<String> = [
            ScreenCaptureTool::definition(),
            ClipboardReadTool::definition(),
            ClipboardWriteTool::definition(),
            ClipboardPasteTool::definition(),
            AppListTool::definition(),
            AppOpenTool::definition(),
        ]
        .into_iter()
        .map(|definition| definition.name)
        .collect();
        assert_eq!(
            names,
            [
                "screen_capture",
                "clipboard_read",
                "clipboard_write",
                "clipboard_paste",
                "app_list",
                "app_open"
            ]
        );
    }
}
