//! Public Open-Meteo geocoding and local-time forecast.
#![expect(
    clippy::indexing_slicing,
    reason = "serde_json::Value indexing returns Null for missing fields and short arrays"
)]
use crate::{
    WeatherDay, WeatherHour, WeatherResult,
    http::{Place, get, no_place},
    types::{malformed, temperature},
};
use roomkit_tools_core::ToolError;
use serde_json::Value;

fn condition(code: &Value) -> String {
    match code.as_u64() {
        Some(0) => "clear",
        Some(1) => "mainly_clear",
        Some(2) => "partly_cloudy",
        Some(3) => "cloudy",
        Some(45 | 48) => "fog",
        Some(51 | 53 | 55) => "drizzle",
        Some(56 | 57 | 66 | 67) => "freezing_rain",
        Some(61 | 63 | 65) => "rain",
        Some(71 | 73 | 75 | 77) => "snow",
        Some(80..=82) => "rain_showers",
        Some(85 | 86) => "snow_showers",
        Some(95 | 96 | 99) => "thunderstorm",
        _ => "unknown",
    }
    .into()
}

fn daylight(value: &Value) -> Option<bool> {
    value.as_u64().map(|flag| flag == 1)
}

fn choose(payload: &Value, hint: &str) -> Result<Place, ToolError> {
    let places = payload["results"].as_array().ok_or_else(no_place)?;
    let hints: Vec<_> = hint
        .split(',')
        .map(|part| part.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    places
        .iter()
        .filter_map(|hit| {
            let place = Place::parse(
                &hit["name"],
                &hit["admin1"],
                &hit["country_code"],
                &hit["latitude"],
                &hit["longitude"],
            )?;
            let labels = format!(
                "{}, {}",
                place.name,
                hit["country"].as_str().unwrap_or_default()
            )
            .to_lowercase();
            let score = hints
                .iter()
                .filter(|h| labels.split(", ").any(|s| s == h.as_str()))
                .count();
            Some((score, place))
        })
        .reduce(|a, b| if b.0 > a.0 { b } else { a })
        .map(|(_, p)| p)
        .ok_or_else(no_place)
}

pub(crate) async fn read(location: &str, language: &str) -> Result<WeatherResult, ToolError> {
    let (city, hint) = location.split_once(',').unwrap_or((location, ""));
    let hits = get(
        "https://geocoding-api.open-meteo.com/v1/search",
        &[
            ("name", city.trim()),
            ("language", language),
            ("count", "10"),
            ("format", "json"),
        ],
    )
    .await?;
    let place = choose(&hits, hint)?;
    let payload = get(
        "https://api.open-meteo.com/v1/forecast",
        &[
            ("latitude", &place.lat),
            ("longitude", &place.lon),
            ("timezone", "auto"),
            ("forecast_days", "7"),
            ("wind_speed_unit", "kmh"),
            (
                "current",
                concat!(
                    "temperature_2m,relative_humidity_2m,apparent_temperature,",
                    "is_day,precipitation,weather_code,wind_speed_10m"
                ),
            ),
            (
                "hourly",
                "temperature_2m,weather_code,is_day,precipitation_probability",
            ),
            (
                "daily",
                "weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum",
            ),
        ],
    )
    .await?;
    parse(place.name, &payload)
}

pub(super) fn parse(location: String, payload: &Value) -> Result<WeatherResult, ToolError> {
    let now = &payload["current"];
    let time = now["time"]
        .as_str()
        .ok_or_else(malformed)?
        .parse::<jiff::civil::DateTime>()
        .map_err(|_| malformed())?;
    let h = &payload["hourly"];
    let hourly = h["time"]
        .as_array()
        .into_iter()
        .flatten()
        .take(170)
        .enumerate()
        .filter_map(|(i, t)| {
            let instant = t.as_str()?.parse::<jiff::civil::DateTime>().ok()?;
            if instant < time {
                return None;
            }
            Some(WeatherHour {
                time: instant.strftime("%Y-%m-%dT%H:%M").to_string(),
                temperature_c: temperature(&h["temperature_2m"][i])?,
                condition: condition(&h["weather_code"][i]),
                is_day: daylight(&h["is_day"][i]),
                precipitation_probability: h["precipitation_probability"][i].as_f64(),
            })
        })
        .collect();
    let d = &payload["daily"];
    let daily = d["time"]
        .as_array()
        .into_iter()
        .flatten()
        .take(7)
        .enumerate()
        .filter_map(|(i, t)| {
            Some(WeatherDay {
                day: t.as_str()?.parse::<jiff::civil::Date>().ok()?.to_string(),
                condition: condition(&d["weather_code"][i]),
                temperature_min_c: temperature(&d["temperature_2m_min"][i])?,
                temperature_max_c: temperature(&d["temperature_2m_max"][i])?,
                precipitation_mm: d["precipitation_sum"][i].as_f64(),
            })
        })
        .collect();
    Ok(WeatherResult {
        provider: "open-meteo".into(),
        location,
        observed_at: time.strftime("%Y-%m-%dT%H:%M").to_string(),
        target_date: time.date().to_string(),
        temperature_c: temperature(&now["temperature_2m"]).ok_or_else(malformed)?,
        condition: condition(&now["weather_code"]),
        is_day: daylight(&now["is_day"]),
        apparent_temperature_c: temperature(&now["apparent_temperature"]),
        humidity_percent: now["relative_humidity_2m"].as_f64(),
        wind_kph: now["wind_speed_10m"].as_f64(),
        precipitation_mm: now["precipitation"].as_f64(),
        hourly,
        daily,
    })
}
