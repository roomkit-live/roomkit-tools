//! Host-selected weather services, independent of the model's arguments.
use crate::{WeatherResult, city, language_code, open_meteo, openweathermap};
use roomkit_tools_core::ToolError;
use std::{fmt, future::Future, pin::Pin, time::Duration};
use tokio_util::sync::CancellationToken;

/// A normalized observation and the full set of available forecasts.
pub type WeatherFuture<'a> =
    Pin<Box<dyn Future<Output = Result<WeatherResult, ToolError>> + Send + 'a>>;

/// Implementations supply all local days in one reading. The tool caches that
/// reading and selects the requested date. Keep credentials out of Debug.
pub trait WeatherBackend: fmt::Debug + Send + Sync {
    /// Stable service identifier.
    fn name(&self) -> &str;
    /// Fetch the unfiltered reading, respecting cancellation.
    fn read<'a>(
        &'a self,
        location: &'a str,
        language: &'a str,
        cancel: &'a CancellationToken,
    ) -> WeatherFuture<'a>;
}

pub(crate) async fn bounded<T>(
    work: impl Future<Output = Result<T, ToolError>>,
    cancel: &CancellationToken,
) -> Result<T, ToolError> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(ToolError::Cancelled),
        result = tokio::time::timeout(Duration::from_secs(8), work) =>
            result.map_err(|_| ToolError::LimitExceeded("weather deadline exceeded".into()))?,
    }
}

/// Keyless Open-Meteo geocoding and forecasts.
#[derive(Debug, Default)]
pub struct OpenMeteo;

impl OpenMeteo {
    /// Construct without I/O.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl WeatherBackend for OpenMeteo {
    fn name(&self) -> &'static str {
        "open-meteo"
    }

    fn read<'a>(
        &'a self,
        location: &'a str,
        language: &'a str,
        cancel: &'a CancellationToken,
    ) -> WeatherFuture<'a> {
        Box::pin(async move {
            bounded(
                open_meteo::read(&city(location)?, &language_code(language)?),
                cancel,
            )
            .await
        })
    }
}

/// `OpenWeatherMap` current conditions and three-hour forecasts.
pub struct OpenWeatherMap {
    api_key: String,
}

impl fmt::Debug for OpenWeatherMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenWeatherMap").finish_non_exhaustive()
    }
}

impl OpenWeatherMap {
    /// Construct without I/O.
    ///
    /// # Errors
    /// Rejects an empty key.
    pub fn new(api_key: String) -> Result<Self, ToolError> {
        if api_key.trim().is_empty() {
            return Err(ToolError::InvalidInput(
                "OpenWeatherMap needs an API key".into(),
            ));
        }
        Ok(Self { api_key })
    }
}

impl WeatherBackend for OpenWeatherMap {
    fn name(&self) -> &'static str {
        "openweathermap"
    }

    fn read<'a>(
        &'a self,
        location: &'a str,
        language: &'a str,
        cancel: &'a CancellationToken,
    ) -> WeatherFuture<'a> {
        Box::pin(async move {
            language_code(language)?;
            bounded(
                openweathermap::read(&city(location)?, &self.api_key),
                cancel,
            )
            .await
        })
    }
}
