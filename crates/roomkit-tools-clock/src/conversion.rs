//! Convert a wall time without silently moving it across a clock change.
use crate::{
    ClockBackend, ClockReading, calendar::resolve_date, invalid, now, output, zones::Zone,
};
use jiff::{civil::DateTime, tz::AmbiguousOffset};
use roomkit_tools_core::{Definition, Output, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Wall time and date in the source zone.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConvertTimeInput {
    /// Source time in 24-hour HH:MM.
    pub time: String,
    /// Source city, IANA time zone or local.
    pub from_timezone: String,
    /// Destination city, IANA time zone or local.
    pub to_timezone: String,
    /// Source date as YYYY-MM-DD, today (default), tomorrow or yesterday.
    pub date: Option<String>,
}

impl ConvertTimeInput {
    /// Default to today in the source zone.
    pub fn new(
        time: impl Into<String>,
        from_timezone: impl Into<String>,
        to_timezone: impl Into<String>,
    ) -> Self {
        Self {
            time: time.into(),
            from_timezone: from_timezone.into(),
            to_timezone: to_timezone.into(),
            date: None,
        }
    }
}

/// A fixed instant shown in two zones.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ConversionResult {
    /// Original date and time.
    pub source: ClockReading,
    /// Converted reading, with the day change relative to source.
    pub destination: ClockReading,
    /// UTC instant for the conversion.
    pub utc: String,
}

/// Convert one local date and time to another zone.
#[derive(Debug, Clone)]
pub struct ConvertTimeTool {
    backend: Arc<dyn ClockBackend>,
}
impl ConvertTimeTool {
    /// Bind the clock for resolving relative dates.
    pub fn new(backend: Arc<dyn ClockBackend>) -> Self {
        Self { backend }
    }
    /// Public schema and instructions.
    pub fn definition() -> Definition {
        Definition::new::<ConvertTimeInput, ConversionResult>(
            "convert_time",
            "Convert a specific time between two cities or IANA time zones, using the source date and its daylight saving rules. Use local for the user's zone. Report any date change. Ask for clarification if a time does not exist or occurs twice.",
        )
    }
    /// Convert the same instant between zones.
    /// # Errors
    /// Rejects unknown places, invalid dates, skipped or repeated times, and cancellation.
    pub async fn convert_time(
        &self,
        input: ConvertTimeInput,
        cancel: &CancellationToken,
    ) -> Result<Output<ConversionResult>, ToolError> {
        let clock = self.backend.as_ref();
        let current = now(clock, cancel).await?;
        if input.from_timezone.trim().is_empty() || input.to_timezone.trim().is_empty() {
            return Err(invalid("Provide both the source and destination zones."));
        }
        let from = Zone::resolve(Some(&input.from_timezone), clock)?;
        let to = Zone::resolve(Some(&input.to_timezone), clock)?;
        let day = resolve_date(input.date.as_deref(), from.tz.to_datetime(current).date())?;
        let bad_time = || invalid("Use a 24-hour time in HH:MM format.");
        let civil: DateTime = format!("{day}T{}", input.time)
            .parse()
            .map_err(|_| bad_time())?;
        if input.time.len() != 5 || civil.strftime("%H:%M").to_string() != input.time {
            return Err(bad_time());
        }
        let resolved = from.tz.to_ambiguous_timestamp(civil);
        match resolved.offset() {
            AmbiguousOffset::Gap { .. } => {
                return Err(invalid(
                    "That local time does not exist because the clocks move forward. Ask for another time.",
                ));
            }
            AmbiguousOffset::Fold { .. } => {
                return Err(invalid(
                    "That local time occurs twice because the clocks move back. Ask for a UTC time or another time.",
                ));
            }
            AmbiguousOffset::Unambiguous { .. } => (),
        }
        let at = resolved.unambiguous().map_err(|_| bad_time())?;
        output(ConversionResult {
            source: from.read(at, day)?,
            destination: to.read(at, day)?,
            utc: at.to_string(),
        })
    }
}
