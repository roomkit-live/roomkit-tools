//! Why the desktop refused, stopped or could not be read.

/// The outcome of a desktop operation.
pub type Result<T> = std::result::Result<T, Error>;

/// A failure that the host can explain to the user. The technical cause goes
/// to [`crate::Host::log`] when it happens. A failed input may have been
/// partly delivered: never repeat it automatically.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// No backend exists for this system.
    #[error("desktop control is unavailable on this system")]
    Unsupported,
    /// The desktop has no usable service to share its screen and input.
    #[error("the desktop cannot share its screen and input")]
    SharingUnavailable,
    /// The user or the system refused the screen, the pointer or the keyboard.
    #[error("screen, pointer or keyboard access was refused")]
    AccessDenied,
    /// Nobody answered the system's sharing dialog.
    #[error("the sharing dialog was not answered")]
    AccessTimeout,
    /// Linux needs the host's window to be an X11 or XWayland window.
    #[error("the host window is not on a local X11 display")]
    HostWindow,
    /// No current image of the screen.
    #[error("no recent image of the screen")]
    Capture,
    /// The system did not accept the input.
    #[error("the input was not delivered")]
    Input,
    /// Keyboard input stopped, and a key can still be down.
    #[error("keyboard input was interrupted")]
    Keyboard,
    /// The pointer was moved by hand on its way to the target.
    #[error("the pointer was moved during its travel")]
    PointerMoved,
    /// The user is holding a key or a button, or moved the pointer.
    #[error("local input is active")]
    LocalInput,
    /// A held press was released early, by the user or a change of focus.
    #[error("the held press was interrupted")]
    Interrupted,
    /// The window under the gesture has more privileges than the host.
    #[error("the target window has more privileges than the host")]
    Elevated,
    /// The active keyboard layout has no key for a character of the text.
    #[error("the active keyboard layout cannot type this text")]
    TextLayout,
    /// The active keyboard layout has no plain key for the shortcut.
    #[error("the active keyboard layout has no key for this shortcut")]
    ShortcutLayout,
    /// The host's own check rejected the target.
    #[error("the host rejected the target")]
    Refused,
    /// The control that has the keyboard was not named in time, and the next
    /// key could activate it.
    #[error("the focused control was not identified in time")]
    Unidentified,
    /// A secret only goes to a field that hides what is typed.
    #[error("the focused control does not hide what is typed")]
    NotHidden,
}
