//! The backend receives an unambiguous civil day, never a relative expression.
use jiff::{
    ZonedDateTime,
    civil::{Date, DateTime},
};
use roomkit_tools_core::ToolError;

fn bad_day() -> ToolError {
    ToolError::InvalidInput("Use YYYY-MM-DD, today, tomorrow or yesterday".into())
}

pub(crate) fn day(text: &str) -> Result<Date, ToolError> {
    let date: Date = text.parse().map_err(|_| bad_day())?;
    if text.len() != 10 || date.to_string() != text {
        return Err(bad_day());
    }
    Ok(date)
}

/// Resolve public inputs before dispatching to a host backend.
/// # Errors
/// Rejects invalid or noncanonical dates.
#[doc(hidden)]
pub fn resolve_day(date: Option<&str>, reminders: bool) -> Result<Option<String>, ToolError> {
    let text = date.unwrap_or_default().trim();
    if reminders && matches!(text, "" | "all") {
        return Ok(None);
    }
    let today = ZonedDateTime::now().date();
    let date = match text {
        "" | "today" => today,
        "tomorrow" => today.tomorrow().map_err(|_| bad_day())?,
        "yesterday" => today.yesterday().map_err(|_| bad_day())?,
        _ => day(text)?,
    };
    Ok(Some(date.to_string()))
}

pub(crate) fn local(text: &str) -> Result<DateTime, ToolError> {
    if text.len() == 10 {
        return Ok(day(text).map_err(|_| crate::invalid())?.at(0, 0, 0, 0));
    }
    let dt: DateTime = text.parse().map_err(|_| crate::invalid())?;
    if text.len() != 16 || dt.strftime("%Y-%m-%dT%H:%M").to_string() != text {
        return Err(crate::invalid());
    }
    Ok(dt)
}
