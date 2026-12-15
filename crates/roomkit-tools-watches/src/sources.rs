use roomkit_tools_core::ToolError;
use roomkit_tools_weather::WeatherBackend;
use roomkit_tools_web::{FetchFormat, WebFetchInput, WebFetchLimits, WebFetchTool};
use std::{fmt, future::Future, pin::Pin, sync::Arc};
use tokio_util::sync::CancellationToken;

/// A reading in the requested unit. Missing or unverifiable means None.
pub type WatchFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<f64>, ToolError>> + Send + 'a>>;

/// Host-selected read-only service. Never switch sources on failure.
pub trait WatchBackend: fmt::Debug + Send + Sync {
    /// Stable provider key stored with the watch.
    fn name(&self) -> &str;
    /// Read the exact requested quantity.
    fn read<'a>(
        &'a self,
        resource: &'a str,
        measure: &'a str,
        reading_unit: &'a str,
        cancel: &'a CancellationToken,
    ) -> WatchFuture<'a>;
}

/// Host-owned extraction from untrusted text. Return only verified numbers.
pub trait WatchExtractor: fmt::Debug + Send + Sync {
    /// The extractor receives neither a target value nor a conversation.
    fn extract<'a>(
        &'a self,
        page: &'a str,
        measure: &'a str,
        reading_unit: &'a str,
        cancel: &'a CancellationToken,
    ) -> WatchFuture<'a>;
}

/// Public HTTPS page with no redirects and no partial-page readings.
#[derive(Debug, Clone)]
pub struct WebWatch {
    extractor: Arc<dyn WatchExtractor>,
}
impl WebWatch {
    /// Bind an extractor without fetching anything.
    pub fn new(extractor: Arc<dyn WatchExtractor>) -> Self {
        Self { extractor }
    }
}
impl WatchBackend for WebWatch {
    fn name(&self) -> &'static str {
        "web"
    }
    fn read<'a>(
        &'a self,
        resource: &'a str,
        measure: &'a str,
        reading_unit: &'a str,
        cancel: &'a CancellationToken,
    ) -> WatchFuture<'a> {
        Box::pin(async move {
            if !resource.starts_with("https://") || resource.contains(['?', '#', '\\']) {
                return Err(ToolError::InvalidInput(
                    "Expected a direct HTTPS page".into(),
                ));
            }
            let tool = WebFetchTool::new().with_limits(WebFetchLimits {
                max_redirects: 0,
                max_output_bytes: 24000,
                ..Default::default()
            })?;
            let mut input = WebFetchInput::new(resource);
            input.format = FetchFormat::Text;
            let data = tool.fetch(input, cancel).await?.data;
            if !data.http_ok || data.truncated || data.content.trim().is_empty() {
                return Ok(None);
            }
            self.extractor
                .extract(&data.content, measure, reading_unit, cancel)
                .await
        })
    }
}

/// Current conditions read from the host's chosen weather backend.
#[derive(Debug, Clone)]
pub struct WeatherWatch {
    backend: Arc<dyn WeatherBackend>,
    key: String,
}
impl WeatherWatch {
    /// Pin the weather provider's identity.
    pub fn new(backend: Arc<dyn WeatherBackend>) -> Self {
        Self {
            key: format!("weather:{}", backend.name()),
            backend,
        }
    }
}
impl WatchBackend for WeatherWatch {
    fn name(&self) -> &str {
        &self.key
    }
    fn read<'a>(
        &'a self,
        resource: &'a str,
        measure: &'a str,
        reading_unit: &'a str,
        cancel: &'a CancellationToken,
    ) -> WatchFuture<'a> {
        Box::pin(async move {
            let weather = self.backend.read(resource, "en", cancel).await?;
            Ok(match (measure, reading_unit) {
                ("temperature_c", "°C") => Some(weather.temperature_c),
                ("humidity_percent", "%") => weather.humidity_percent,
                ("wind_kph", "km/h") => weather.wind_kph,
                ("precipitation_mm", "mm") => weather.precipitation_mm,
                _ => None,
            })
        })
    }
}
