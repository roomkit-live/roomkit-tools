//! Simple desktop assistance for an agent working beside a person: look at the
//! screen, take a photo with a camera, read and write the clipboard, paste
//! where the person clicked, read the selection and the window in front, set
//! the volume, press media keys, start a timer, and open applications and web
//! pages.
//!
//! The person drives; each tool does one action when asked. These tools do not
//! filter what they see or copy: a capture shows whatever is on screen, a photo
//! whatever is before the camera, and the clipboard may hold anything, so a
//! person keeps secrets off the screen and out of the clipboard before asking.
//!
//! What works depends on the system and the desktop: each tool's
//! `is_available()` says whether the host's desktop serves it, and a call it
//! does not serve reports an unsupported resource that names the system.
// The desktop crate's only unsafe code is `win32`, Win32 on Windows, and
// `avf`, AVFoundation on macOS, which have no safe interface. Every other
// module forbids it.
#![deny(unsafe_code)]

#[forbid(unsafe_code)]
mod apps;
#[cfg(target_os = "macos")]
mod avf;
#[forbid(unsafe_code)]
mod camera;
#[forbid(unsafe_code)]
mod capture;
#[forbid(unsafe_code)]
pub mod events;
#[forbid(unsafe_code)]
mod helper;
#[forbid(unsafe_code)]
mod linux;
#[forbid(unsafe_code)]
mod local;
#[forbid(unsafe_code)]
mod macos;
#[forbid(unsafe_code)]
mod platform;
#[cfg(target_os = "linux")]
#[forbid(unsafe_code)]
mod portal;
#[forbid(unsafe_code)]
mod timer;
#[forbid(unsafe_code)]
mod types;
#[cfg(windows)]
#[forbid(unsafe_code)]
mod win;
#[cfg(windows)]
mod win32;

pub use local::LocalDesktop;
pub use types::{
    ActiveWindowInput, ActiveWindowResult, AppListInput, AppListResult, AppOpenInput,
    AppOpenResult, AudioVolumeInput, AudioVolumeResult, CameraCaptureInput, CameraCaptureResult,
    CameraInfo, CameraListInput, CameraListResult, ClipboardPasteInput, ClipboardPasteResult,
    ClipboardReadInput, ClipboardReadResult, ClipboardWriteInput, ClipboardWriteResult,
    DesktopLimits, MediaAction, MediaControlInput, MediaControlResult, ScreenCaptureInput,
    ScreenCaptureResult, ScreenCaptureTarget, SelectedTextInput, SelectedTextResult,
    TimerCancelInput, TimerCancelResult, TimerClock, TimerInfo, TimerListInput, TimerListResult,
    TimerStartInput, TimerStartResult,
};

use roomkit_tools_core::{Definition, Output, ToolError};
use std::{fmt::Debug, future::Future, pin::Pin, sync::Arc};
use tokio_util::sync::CancellationToken;

/// The names of the desktop tools, as their definitions give them.
pub(crate) const DESKTOP_TOOLS: [&str; 15] = [
    "screen_capture",
    "camera_list",
    "camera_capture",
    "clipboard_read",
    "clipboard_write",
    "clipboard_paste",
    "active_window",
    "selected_text",
    "audio_volume",
    "media_control",
    "timer_start",
    "timer_list",
    "timer_cancel",
    "app_list",
    "app_open",
];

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

    /// Whether this desktop serves the tool whose definition is named `tool`,
    /// under the same rules as [`DesktopBackend::is_available`]. By default,
    /// every desktop tool of an available desktop.
    fn supports(&self, tool: &str) -> bool {
        DESKTOP_TOOLS.contains(&tool) && self.is_available()
    }

    /// Capture the frontmost window or the whole main display.
    fn capture_screen<'a>(
        &'a self,
        _arguments: ScreenCaptureInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ScreenCaptureResult> {
        unsupported()
    }

    /// List the cameras, the default one first.
    fn list_cameras<'a>(
        &'a self,
        _arguments: CameraListInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, CameraListResult> {
        unsupported()
    }

    /// Take a photo with the named camera or the default one.
    fn capture_camera<'a>(
        &'a self,
        _arguments: CameraCaptureInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, CameraCaptureResult> {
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

    /// Name the application, title and page of the window in front.
    fn active_window<'a>(
        &'a self,
        _arguments: ActiveWindowInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, ActiveWindowResult> {
        unsupported()
    }

    /// Read the text selected in the window in front.
    fn selected_text<'a>(
        &'a self,
        _arguments: SelectedTextInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, SelectedTextResult> {
        unsupported()
    }

    /// Change the output volume and mute as asked, then read them.
    fn audio_volume<'a>(
        &'a self,
        _arguments: AudioVolumeInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, AudioVolumeResult> {
        unsupported()
    }

    /// Press a media key for the player in use.
    fn control_media<'a>(
        &'a self,
        _arguments: MediaControlInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, MediaControlResult> {
        unsupported()
    }

    /// Start a timer that tells the person when it ends.
    fn start_timer<'a>(
        &'a self,
        _arguments: TimerStartInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, TimerStartResult> {
        unsupported()
    }

    /// List the timers this desktop runs.
    fn list_timers<'a>(
        &'a self,
        _arguments: TimerListInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, TimerListResult> {
        unsupported()
    }

    /// Cancel a timer this desktop runs.
    fn cancel_timer<'a>(
        &'a self,
        _arguments: TimerCancelInput,
        _cancel: &'a CancellationToken,
    ) -> DesktopFuture<'a, TimerCancelResult> {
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

/// A tool over a host-selected desktop: its contract, whether that desktop
/// serves it, and its call, which checks the arguments first.
macro_rules! desktop_tool {
    (
        $(#[$doc:meta])*
        $tool:ident($wire:literal, $description:expr):
        $input:ident => $result:ident by $method:ident;
        $(#[$call_doc:meta])*
        check($arguments:ident) $check:block
    ) => {
        $(#[$doc])*
        #[derive(Clone, Debug)]
        pub struct $tool {
            backend: Arc<dyn DesktopBackend>,
        }

        impl $tool {
            /// Use the desktop selected by the host.
            pub fn new(backend: Arc<dyn DesktopBackend>) -> Self {
                Self { backend }
            }

            /// The model-facing contract.
            pub fn definition() -> Definition {
                Definition::new::<$input, $result>($wire, $description)
            }

            /// Whether the host's desktop serves this tool, found without
            /// starting a process or reading the screen or the clipboard.
            pub fn is_available(&self) -> bool {
                self.backend.supports($wire)
            }

            $(#[$call_doc])*
            pub async fn call(
                &self,
                $arguments: $input,
                cancel: &CancellationToken,
            ) -> Result<Output<$result>, ToolError> {
                $check
                self.backend.$method($arguments, cancel).await
            }
        }
    };
}

desktop_tool! {
    /// Look at what the person sees: the frontmost window or the main display.
    ScreenCaptureTool(
        "screen_capture",
        "Look at the person's screen: capture the frontmost window (not this assistant's own), or the whole main display with target=\"screen\". Use it when the person asks you to look at what they see."
    ): ScreenCaptureInput => ScreenCaptureResult by capture_screen;
    /// Capture and prepare the pixels.
    ///
    /// # Errors
    /// Reports an unsupported desktop, a missing permission or helper program,
    /// cancellation, the deadline and limits.
    check(arguments) {}
}

desktop_tool! {
    /// List the cameras a photo can be taken with.
    CameraListTool(
        "camera_list",
        "List the cameras of this computer, by the names camera_capture accepts, and say which one it uses when none is named. Listing turns no camera on."
    ): CameraListInput => CameraListResult by list_cameras;
    /// Read the connected cameras.
    ///
    /// # Errors
    /// Reports an unsupported desktop, cancellation and the deadline.
    check(arguments) {}
}

desktop_tool! {
    /// Take a photo with a camera and look at it.
    CameraCaptureTool(
        "camera_capture",
        "Take a photo with a camera of this computer and look at it: the default camera, or one named from camera_list. Use it when the person asks you to look through the camera or to take a photo; the camera's light shows while it works."
    ): CameraCaptureInput => CameraCaptureResult by capture_camera;
    /// Take and prepare the photo.
    ///
    /// # Errors
    /// Refuses an empty camera name; reports an unsupported desktop, an
    /// unknown or ambiguous camera, a camera in use or refused by the system's
    /// privacy settings, a missing helper program, cancellation, the deadline
    /// and limits.
    check(arguments) {
        if arguments.camera.as_deref().is_some_and(|camera| camera.trim().is_empty()) {
            return Err(ToolError::InvalidInput(
                "Name a camera from camera_list, or omit camera for the default one.".into(),
            ));
        }
    }
}

desktop_tool! {
    /// Read the text the person copied.
    ClipboardReadTool(
        "clipboard_read",
        "Read the text the person copied to the clipboard."
    ): ClipboardReadInput => ClipboardReadResult by read_clipboard;
    /// Read the clipboard's text within the host's byte limit.
    ///
    /// # Errors
    /// Reports an unsupported desktop, a missing helper program, cancellation and the deadline.
    check(arguments) {}
}

desktop_tool! {
    /// Put text on the clipboard for the person to paste.
    ClipboardWriteTool(
        "clipboard_write",
        "Put text on the clipboard for the person to paste themselves."
    ): ClipboardWriteInput => ClipboardWriteResult by write_clipboard;
    /// Replace the clipboard's content.
    ///
    /// # Errors
    /// Refuses empty text; reports an unsupported desktop, the byte limit, a
    /// missing helper program and the deadline.
    check(arguments) {
        if arguments.text.is_empty() {
            return Err(ToolError::InvalidInput("The text to copy is empty.".into()));
        }
    }
}

desktop_tool! {
    /// Paste text where the person put the keyboard focus.
    ClipboardPasteTool(
        "clipboard_paste",
        "Paste text into the field that has the keyboard focus: the text goes on the clipboard and the paste shortcut is pressed. The person clicks where the text goes first; call it when they say to paste."
    ): ClipboardPasteInput => ClipboardPasteResult by paste;
    /// Copy the text, then press the paste shortcut.
    ///
    /// # Errors
    /// Refuses empty text; reports an unsupported desktop, a refused keystroke
    /// (the text stays on the clipboard), a missing helper program,
    /// cancellation and the deadline.
    check(arguments) {
        if arguments.text.is_empty() {
            return Err(ToolError::InvalidInput(
                "The text to paste is empty.".into(),
            ));
        }
    }
}

desktop_tool! {
    /// Name the window the person is looking at, without capturing it.
    ActiveWindowTool(
        "active_window",
        "Name the application and window in front (not this assistant's own) and, for a browser, the address of the page shown, without capturing the screen."
    ): ActiveWindowInput => ActiveWindowResult by active_window;
    /// Read the window in front.
    ///
    /// # Errors
    /// Reports an unsupported desktop, a missing helper program, cancellation and the deadline.
    check(arguments) {}
}

desktop_tool! {
    /// Read the text the person selected.
    SelectedTextTool(
        "selected_text",
        "Read the text the person selected in the window in front. Where the selection has to be copied to be read, the clipboard then holds it. To replace the selection, call clipboard_paste while it is still selected."
    ): SelectedTextInput => SelectedTextResult by selected_text;
    /// Read the selection within the host's byte limit.
    ///
    /// # Errors
    /// Reports an unsupported desktop, a missing permission or helper program,
    /// cancellation and the deadline.
    check(arguments) {}
}

desktop_tool! {
    /// Read or change the output volume.
    AudioVolumeTool(
        "audio_volume",
        "Read the computer's output volume (0 to 100) and whether it is muted, or change them: give level, muted, or both."
    ): AudioVolumeInput => AudioVolumeResult by audio_volume;
    /// Apply the requested changes, then read the volume.
    ///
    /// # Errors
    /// Refuses a level over 100; reports an unsupported desktop, an output
    /// without volume control and a missing helper program.
    check(arguments) {
        if arguments.level.is_some_and(|level| level > 100) {
            return Err(ToolError::InvalidInput(
                "The volume level goes from 0 to 100.".into(),
            ));
        }
    }
}

desktop_tool! {
    /// Press a media key: play or pause, next or previous track.
    MediaControlTool(
        "media_control",
        "Press a media key for the player in use: play_pause, next or previous."
    ): MediaControlInput => MediaControlResult by control_media;
    /// Send the media key.
    ///
    /// # Errors
    /// Reports an unsupported desktop, no player, a missing permission or
    /// helper program, and the deadline.
    check(arguments) {}
}

desktop_tool! {
    /// Start a timer that tells the person when it ends.
    TimerStartTool(
        "timer_start",
        "Start a timer of the given number of seconds, with an optional label in the person's words: \"a 5-minute timer for the pasta\" is seconds=300, label=\"pasta\". The person is told when it ends."
    ): TimerStartInput => TimerStartResult by start_timer;
    /// Start the timer.
    ///
    /// # Errors
    /// Refuses a length outside 1 second to 24 hours and a label over one line
    /// of 100 characters; reports an unsupported desktop, a missing shortcut or
    /// helper program, too many running timers and the deadline.
    check(arguments) {
        if !(1..=86_400).contains(&arguments.seconds) {
            return Err(ToolError::InvalidInput(
                "A timer lasts from 1 second to 24 hours (86,400 seconds).".into(),
            ));
        }
        if let Some(label) = &arguments.label
            && (label.chars().count() > 100 || label.chars().any(char::is_control))
        {
            return Err(ToolError::InvalidInput(
                "A timer's label is one line of at most 100 characters.".into(),
            ));
        }
    }
}

desktop_tool! {
    /// List the timers this application runs.
    TimerListTool(
        "timer_list",
        "List the timers this application runs, with their numbers and the time each has left. Timers in the Clock app are not listed: the person sees them there."
    ): TimerListInput => TimerListResult by list_timers;
    /// Read the running timers.
    ///
    /// # Errors
    /// Reports an unsupported desktop.
    check(arguments) {}
}

desktop_tool! {
    /// Cancel a timer this application runs.
    TimerCancelTool(
        "timer_cancel",
        "Cancel a timer this application runs, by its id from timer_start or timer_list; the id may be omitted when only one runs. A timer in the Clock app is cancelled there by the person."
    ): TimerCancelInput => TimerCancelResult by cancel_timer;
    /// Cancel the timer.
    ///
    /// # Errors
    /// Refuses an unknown id, and no id while none or several run; reports an
    /// unsupported desktop.
    check(arguments) {}
}

desktop_tool! {
    /// List the installed applications.
    AppListTool(
        "app_list",
        "List the applications installed on this computer, by the names app_open accepts."
    ): AppListInput => AppListResult by list_applications;
    /// Read the installed applications.
    ///
    /// # Errors
    /// Reports an unsupported desktop and cancellation.
    check(arguments) {}
}

desktop_tool! {
    /// Open an application, a web page or a mail address.
    AppOpenTool(
        "app_open",
        "Open an installed application by name (\"Chrome\" finds Google Chrome), an http, https or mailto URL in its default application, or a URL in a named application."
    ): AppOpenInput => AppOpenResult by open_application;
    /// Open what the arguments name.
    ///
    /// # Errors
    /// Refuses a call naming nothing, another URL scheme and an unknown or
    /// ambiguous application; reports an unsupported desktop, a missing helper
    /// program and the deadline.
    check(arguments) {
        if arguments.application.is_none() && arguments.url.is_none() {
            return Err(ToolError::InvalidInput(
                "Name an application, a URL, or both.".into(),
            ));
        }
        if let Some(url) = &arguments.url {
            check_url(url)?;
        }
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

    #[derive(Debug)]
    struct ClipboardOnly;
    impl DesktopBackend for ClipboardOnly {
        fn supports(&self, tool: &str) -> bool {
            tool.starts_with("clipboard_")
        }
    }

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
        for (seconds, label) in [(0, None), (86_401, None), (60, Some("a\nb".to_owned()))] {
            let refused = TimerStartTool::new(Arc::clone(&backend))
                .call(TimerStartInput { seconds, label }, &cancel)
                .await;
            assert!(matches!(refused, Err(ToolError::InvalidInput(_))));
        }
        let loud = AudioVolumeTool::new(Arc::clone(&backend))
            .call(
                AudioVolumeInput {
                    level: Some(101),
                    muted: None,
                },
                &cancel,
            )
            .await;
        assert!(matches!(loud, Err(ToolError::InvalidInput(_))));
        let unnamed = CameraCaptureTool::new(Arc::clone(&backend))
            .call(
                CameraCaptureInput {
                    camera: Some(" ".into()),
                },
                &cancel,
            )
            .await;
        assert!(matches!(unnamed, Err(ToolError::InvalidInput(_))));
        let unsupported = ClipboardReadTool::new(backend)
            .call(ClipboardReadInput {}, &cancel)
            .await;
        assert!(matches!(
            unsupported,
            Err(ToolError::UnsupportedResource(_))
        ));
    }

    #[test]
    fn each_tool_asks_its_desktop_whether_it_is_served() {
        let backend: Arc<dyn DesktopBackend> = Arc::new(ClipboardOnly);
        assert!(ClipboardPasteTool::new(Arc::clone(&backend)).is_available());
        assert!(!ScreenCaptureTool::new(backend).is_available());
        assert!(AppListTool::new(Arc::new(Nothing)).is_available());
        assert!(!Nothing.supports("no_such_tool"));
    }

    #[test]
    fn definitions_name_the_tools_in_order() {
        let names: Vec<String> = [
            ScreenCaptureTool::definition(),
            CameraListTool::definition(),
            CameraCaptureTool::definition(),
            ClipboardReadTool::definition(),
            ClipboardWriteTool::definition(),
            ClipboardPasteTool::definition(),
            ActiveWindowTool::definition(),
            SelectedTextTool::definition(),
            AudioVolumeTool::definition(),
            MediaControlTool::definition(),
            TimerStartTool::definition(),
            TimerListTool::definition(),
            TimerCancelTool::definition(),
            AppListTool::definition(),
            AppOpenTool::definition(),
        ]
        .into_iter()
        .map(|definition| definition.name)
        .collect();
        assert_eq!(names, DESKTOP_TOOLS);
    }
}
