//! Read-only agenda and reminder tools. The host selects each backend independently.
#![deny(unsafe_code)]

mod apple;
mod calendar;
mod dates;
#[cfg(target_os = "macos")]
mod eventkit;
mod reminders;
#[cfg(test)]
mod tests;

pub use apple::{AppleCalendar, AppleReminders};
pub use calendar::{AgendaResult, AgendaTool, CalendarBackend, CalendarEvent, GetAgendaInput};
pub use reminders::{
    GetRemindersInput, ReminderBackend, ReminderItem, RemindersResult, RemindersTool,
};

// Shared with the Python bridge so injected providers use the same contract.
#[doc(hidden)]
pub use calendar::render_agenda;
#[doc(hidden)]
pub use dates::resolve_day;
#[doc(hidden)]
pub use reminders::render_reminders;

use roomkit_tools_core::ToolError;
use std::{future::Future, pin::Pin, time::Duration};
use tokio_util::sync::CancellationToken;

/// A cancellable provider lookup, returning owned values in local time.
pub type AgendaFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, ToolError>> + Send + 'a>>;

const MAX_ITEMS: usize = 18;

async fn bounded<T>(
    work: impl Future<Output = Result<T, ToolError>>,
    cancel: &CancellationToken,
) -> Result<T, ToolError> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(ToolError::Cancelled),
        result = tokio::time::timeout(Duration::from_secs(30), work) => {
            result.map_err(|_| ToolError::LimitExceeded("Calendar or reminders lookup timed out".into()))?
        }
    }
}

fn invalid() -> ToolError {
    ToolError::UnsupportedResource("Invalid calendar or reminder data".into())
}

fn label(value: &str, limit: usize) -> Result<String, ToolError> {
    let line = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() || line.chars().any(char::is_control) {
        return Err(invalid());
    }
    Ok(line.chars().take(limit).collect())
}
