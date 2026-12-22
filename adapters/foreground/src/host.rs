//! What the application that supervises the desktop provides.
use crate::Error;
use std::{
    fmt::{self, Display},
    path::PathBuf,
};

/// The application that owns the consent, the window and the messages.
#[derive(Clone, Debug)]
pub struct Host {
    /// The name shown by the desktop, for example next to a screen share.
    pub name: &'static str,
    /// Whether a control with this label needs the host's attention. A backend
    /// stops looking for labels at the first one, and reports a control whose
    /// place it cannot tell as unanswered only if its label matters.
    pub reviewed: fn(&str) -> bool,
    /// Private file for the single-use token that restores a Linux screen
    /// share without another dialog. Its directory must exist before access is
    /// granted. None asks the user at each start.
    pub grant: Option<PathBuf>,
    /// Receives diagnostics, from any thread. Lines never hold typed text, a
    /// label, a window title, a key, a path or an address.
    pub log: fn(Log<'_>),
}

/// One diagnostic line.
#[derive(Clone, Copy)]
pub enum Log<'a> {
    /// A change of state or a duration.
    Trace(fmt::Arguments<'a>),
    /// Why an operation returned an [`Error`]. A lasting failure repeats, up
    /// to several times per second.
    Failure {
        /// The operation.
        step: &'a dyn Display,
        /// The technical cause.
        cause: &'a dyn Display,
    },
}

impl fmt::Debug for Log<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Trace(line) => f.debug_tuple("Trace").field(line).finish(),
            Self::Failure { step, cause } => f
                .debug_struct("Failure")
                .field("step", &format_args!("{step}"))
                .field("cause", &format_args!("{cause}"))
                .finish(),
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
impl Host {
    pub(crate) fn trace(&self, line: fmt::Arguments<'_>) {
        (self.log)(Log::Trace(line));
    }

    /// Log the cause of `step`, then keep the error to return.
    pub(crate) fn failed(&self, step: impl Display, cause: impl Display, error: Error) -> Error {
        (self.log)(Log::Failure {
            step: &step,
            cause: &cause,
        });
        error
    }
}

#[cfg(test)]
impl Host {
    pub(crate) fn test() -> Self {
        Self {
            name: "RoomKit",
            reviewed: |label| label == "Delete",
            grant: None,
            log: |_| {},
        }
    }
}
