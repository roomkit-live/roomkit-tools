use roomkit_tools_core::ToolError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A location and a local day. Provider, API keys and origins belong to the host.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetWeatherInput {
    /// City or town, optionally followed by region and country. Omit for the configured city.
    pub location: Option<String>,
    /// Days from today at the location. Use 0 for current conditions, 1 for tomorrow.
    #[schemars(range(min = 0, max = 6))]
    pub day_offset: Option<u8>,
    /// Two-letter language of the request for local place names, for example fr or en.
    pub language: Option<String>,
}

/// A forecast sample at a local time. `OpenWeatherMap` returns three-hour intervals.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct WeatherHour {
    /// Local ISO date and hour.
    pub time: String,
    /// Air temperature in Celsius.
    pub temperature_c: f64,
    /// Normalized sky or precipitation code.
    pub condition: String,
    /// Daylight at this hour, when available.
    pub is_day: Option<bool>,
    /// Probability of precipitation, percent.
    pub precipitation_probability: Option<f64>,
}

/// A local civil day's forecast.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct WeatherDay {
    /// Local ISO date.
    pub day: String,
    /// Forecast minimum in Celsius.
    pub temperature_min_c: f64,
    /// Forecast maximum in Celsius.
    pub temperature_max_c: f64,
    /// Normalized daily condition.
    pub condition: String,
    /// Forecast precipitation total in millimetres, if available.
    pub precipitation_mm: Option<f64>,
}

/// Current observation and the available forecast, in metric units.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct WeatherResult {
    /// Host-selected source.
    pub provider: String,
    /// Name returned by the geocoder.
    pub location: String,
    /// Time of the observation, local to the place.
    pub observed_at: String,
    /// Date requested by the caller, local to the place.
    pub target_date: String,
    /// Current temperature in Celsius.
    pub temperature_c: f64,
    /// Normalized current condition.
    pub condition: String,
    /// Whether the observation was in daylight.
    pub is_day: Option<bool>,
    /// Perceived temperature in Celsius.
    pub apparent_temperature_c: Option<f64>,
    /// Relative humidity, percent.
    pub humidity_percent: Option<f64>,
    /// Wind speed in kilometres per hour.
    pub wind_kph: Option<f64>,
    /// Current precipitation in millimetres.
    pub precipitation_mm: Option<f64>,
    /// Samples for the requested date only.
    pub hourly: Vec<WeatherHour>,
    /// Available daily outlook, starting today.
    pub daily: Vec<WeatherDay>,
}

pub(crate) fn malformed() -> ToolError {
    ToolError::UnsupportedResource("weather provider returned incomplete data".into())
}

pub(crate) fn temperature(value: &serde_json::Value) -> Option<f64> {
    value.as_f64().filter(|v| (-150.0..=100.0).contains(v))
}
