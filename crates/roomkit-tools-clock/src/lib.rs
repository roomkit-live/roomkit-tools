//! Offline clock tools. All readings in a response use the same instant.
#![forbid(unsafe_code)]

mod calendar;
mod conversion;
mod current;
#[cfg(test)]
mod tests;
mod zones;

pub use calendar::{DateInfoResult, DateInfoTool, GetDateInfoInput};
pub use conversion::{ConversionResult, ConvertTimeInput, ConvertTimeTool};
pub use current::{CurrentTimeResult, CurrentTimeTool, GetCurrentTimeInput};
pub use zones::ClockReading;

use jiff::{Timestamp, tz::TimeZone};
use roomkit_tools_core::{Output, ToolError};
use std::fmt;
use tokio_util::sync::CancellationToken;

/// Host-owned clock and default time zone. Neither comes from model arguments.
pub trait ClockBackend: fmt::Debug + Send + Sync {
    /// Current instant, in whole Unix seconds.
    fn unix_timestamp(&self) -> i64;
    /// Default IANA time zone, if known.
    fn timezone(&self) -> Option<String>;
}

/// Machine clock and local operating system time zone.
#[derive(Clone, Debug, Default)]
pub struct SystemClock;

impl SystemClock {
    /// Construct without reading the clock.
    pub fn new() -> Self {
        Self
    }
}

impl ClockBackend for SystemClock {
    fn unix_timestamp(&self) -> i64 {
        Timestamp::now().as_second()
    }

    fn timezone(&self) -> Option<String> {
        let zone = TimeZone::try_system().ok()?;
        zone.iana_name().map(str::to_owned)
    }
}

fn invalid(reason: &str) -> ToolError {
    ToolError::InvalidInput(reason.to_owned())
}

async fn now(
    backend: &dyn ClockBackend,
    cancel: &CancellationToken,
) -> Result<Timestamp, ToolError> {
    // Even a batch of purely local queries must yield to a pending cancellation.
    tokio::task::coop::consume_budget().await;
    if cancel.is_cancelled() {
        return Err(ToolError::Cancelled);
    }
    Timestamp::from_second(backend.unix_timestamp())
        .map_err(|_| ToolError::UnsupportedResource("Clock reading outside supported range".into()))
}

fn output<T: serde::Serialize>(result: T) -> Result<Output<T>, ToolError> {
    let text = serde_json::to_string(&result)
        .map_err(|_| ToolError::UnsupportedResource("Unable to format clock result".into()))?;
    Ok(Output::new(result, text))
}
