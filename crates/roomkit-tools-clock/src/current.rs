//! Compare live clocks at one instant.
use crate::{ClockBackend, ClockReading, invalid, now, output, zones::Zone};
use roomkit_tools_core::{Definition, Output, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// One primary clock and up to three additional places.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetCurrentTimeInput {
    /// IANA time zone or city. Omit for local time.
    pub timezone: Option<String>,
    /// Additional cities or IANA zones to display alongside the first.
    pub compare: Option<Vec<String>>,
}

/// Simultaneous time readings.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct CurrentTimeResult {
    /// Primary clock. A single clock shows the day difference from the host if available.
    pub primary: ClockReading,
    /// Other clocks. Day differences are relative to the primary clock.
    pub compare: Vec<ClockReading>,
    /// UTC instant.
    pub utc: String,
    /// Unix seconds for this reading.
    pub unix_timestamp: i64,
}

/// Local or world time, from a host-supplied clock.
#[derive(Debug, Clone)]
pub struct CurrentTimeTool {
    backend: Arc<dyn ClockBackend>,
}

impl CurrentTimeTool {
    /// Bind the host's clock.
    pub fn new(backend: Arc<dyn ClockBackend>) -> Self {
        Self { backend }
    }
    /// Public schema and instructions.
    pub fn definition() -> Definition {
        Definition::new::<GetCurrentTimeInput, CurrentTimeResult>(
            "get_current_time",
            "Get the current local or world time, date and UTC offset. For multiple cities make one call with the first in timezone and up to three others in compare. Give city names directly to preserve their labels. Supply IANA IDs such as Asia/Tokyo for other places. Use local for the user's clock.",
        )
    }
    /// Take one reading and display the same instant in every requested zone.
    /// # Errors
    /// Reports unknown places, too many clocks, an unavailable clock or cancellation.
    pub async fn get_current_time(
        &self,
        input: GetCurrentTimeInput,
        cancel: &CancellationToken,
    ) -> Result<Output<CurrentTimeResult>, ToolError> {
        let clock = self.backend.as_ref();
        let at = now(clock, cancel).await?;
        let others = input.compare.unwrap_or_default();
        if others.len() > 3 || others.iter().any(|s| s.trim().is_empty()) {
            return Err(invalid("Compare at most three additional named places."));
        }
        let zone = Zone::resolve(input.timezone.as_deref(), clock)?;
        let day = zone.tz.to_datetime(at).date();
        let reference = if others.is_empty() {
            Zone::resolve(None, clock).map_or(day, |host| host.tz.to_datetime(at).date())
        } else {
            day
        };
        let primary = zone.read(at, reference)?;
        let compare = others
            .iter()
            .map(|name| Zone::resolve(Some(name), clock)?.read(at, day))
            .collect::<Result<_, _>>()?;
        output(CurrentTimeResult {
            primary,
            compare,
            utc: at.to_string(),
            unix_timestamp: at.as_second(),
        })
    }
}
