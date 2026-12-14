//! Calendar facts use the requested zone's local date.
use crate::{ClockBackend, invalid, now, output, zones::Zone};
use jiff::civil::{Date, Weekday};
use roomkit_tools_core::{Definition, Output, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Query the calendar for one civil date.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetDateInfoInput {
    /// YYYY-MM-DD, today (default), tomorrow or yesterday.
    pub date: Option<String>,
    /// IANA time zone or city. Defaults to local.
    pub timezone: Option<String>,
}

/// ISO calendar details.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct DateInfoResult {
    /// Resolved local date.
    pub date: String,
    /// English weekday name.
    pub day_of_week: String,
    /// ISO week number.
    pub week_number: i8,
    /// ISO week year, which can differ from the calendar year.
    pub week_year: i16,
    /// Calendar quarter, from 1 to 4.
    pub quarter: i8,
    /// Whether the date is a Saturday or Sunday.
    pub is_weekend: bool,
    /// Resolved time zone.
    pub timezone: String,
    /// Display name for the requested zone.
    pub location: String,
}

fn bad_date() -> ToolError {
    invalid("Use YYYY-MM-DD, today, tomorrow or yesterday.")
}

pub(super) fn resolve_date(input: Option<&str>, today: Date) -> Result<Date, ToolError> {
    match input.unwrap_or_default().trim() {
        "" | "today" => Ok(today),
        "tomorrow" => today.tomorrow().map_err(|_| bad_date()),
        "yesterday" => today.yesterday().map_err(|_| bad_date()),
        value => {
            let date: Date = value.parse().map_err(|_| bad_date())?;
            if value.len() != 10 || date.to_string() != value {
                return Err(bad_date());
            }
            Ok(date)
        }
    }
}

/// Date information for an explicit or relative day.
#[derive(Debug, Clone)]
pub struct DateInfoTool {
    backend: Arc<dyn ClockBackend>,
}

impl DateInfoTool {
    /// Bind the clock for this tool.
    pub fn new(backend: Arc<dyn ClockBackend>) -> Self {
        Self { backend }
    }
    /// Public schema and instructions.
    pub fn definition() -> Definition {
        Definition::new::<GetDateInfoInput, DateInfoResult>(
            "get_date_info",
            "Read today's date or a specific date, weekday, ISO week, quarter and weekend status in a city or IANA zone. Use a zone like America/Toronto for precision.",
        )
    }
    /// Resolve the requested local date.
    /// # Errors
    /// Reports an invalid date or time zone, an unavailable clock or cancellation.
    pub async fn get_date_info(
        &self,
        input: GetDateInfoInput,
        cancel: &CancellationToken,
    ) -> Result<Output<DateInfoResult>, ToolError> {
        let at = now(self.backend.as_ref(), cancel).await?;
        let zone = Zone::resolve(input.timezone.as_deref(), self.backend.as_ref())?;
        let date = resolve_date(input.date.as_deref(), zone.tz.to_datetime(at).date())?;
        let week = date.iso_week_date();
        output(DateInfoResult {
            date: date.to_string(),
            day_of_week: date.strftime("%A").to_string(),
            week_number: week.week(),
            week_year: week.year(),
            quarter: (date.month() - 1) / 3 + 1,
            is_weekend: matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday),
            timezone: zone.id,
            location: zone.label,
        })
    }
}
