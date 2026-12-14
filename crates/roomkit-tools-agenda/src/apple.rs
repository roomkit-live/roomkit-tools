//! macOS providers. All queries run off the host's event loop.
use crate::{AgendaFuture, CalendarBackend, CalendarEvent, ReminderBackend, ReminderItem, dates};
use tokio_util::sync::CancellationToken;

/// Calendar accounts visible to the Mac's system calendar store.
#[derive(Debug, Default)]
pub struct AppleCalendar;

impl AppleCalendar {
    /// Construct without opening a calendar or requesting access.
    pub fn new() -> Self {
        Self
    }
    /// Whether the platform has the backend. Never prompts.
    pub fn is_available(&self) -> bool {
        cfg!(target_os = "macos")
    }
}

impl CalendarBackend for AppleCalendar {
    fn name(&self) -> &'static str {
        "apple-calendar"
    }
    fn events<'a>(
        &'a self,
        date: &'a str,
        cancel: &'a CancellationToken,
    ) -> AgendaFuture<'a, Vec<CalendarEvent>> {
        Box::pin(async move {
            let day = dates::day(date)?;
            #[cfg(target_os = "macos")]
            {
                crate::eventkit::query(move |token| crate::eventkit::events(day, token), cancel)
                    .await
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (day, cancel);
                Err(unavailable())
            }
        })
    }
}

/// Incomplete reminders in the Mac's system reminder store.
#[derive(Debug, Default)]
pub struct AppleReminders;

impl AppleReminders {
    /// Construct without opening reminders or requesting access.
    pub fn new() -> Self {
        Self
    }
    /// Whether the platform has the backend. Never prompts.
    pub fn is_available(&self) -> bool {
        cfg!(target_os = "macos")
    }
}

impl ReminderBackend for AppleReminders {
    fn name(&self) -> &'static str {
        "apple-reminders"
    }
    fn reminders<'a>(
        &'a self,
        date: Option<&'a str>,
        cancel: &'a CancellationToken,
    ) -> AgendaFuture<'a, Vec<ReminderItem>> {
        Box::pin(async move {
            let day = date.map(dates::day).transpose()?;
            #[cfg(target_os = "macos")]
            {
                crate::eventkit::query(move |token| crate::eventkit::reminders(day, token), cancel)
                    .await
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (day, cancel);
                Err(unavailable())
            }
        })
    }
}

#[cfg(not(target_os = "macos"))]
fn unavailable() -> roomkit_tools_core::ToolError {
    roomkit_tools_core::ToolError::UnsupportedResource(
        "Apple Calendar and Reminders require macOS".into(),
    )
}
