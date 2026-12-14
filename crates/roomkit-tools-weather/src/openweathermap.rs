//! `OpenWeatherMap` current conditions plus the five-day, three-hour feed.
#![expect(
    clippy::indexing_slicing,
    reason = "serde_json::Value indexing returns Null for missing fields and short arrays"
)]
use crate::{
    WeatherDay, WeatherHour, WeatherResult,
    http::{Place, get, no_place},
    types::{malformed, temperature},
};
use jiff::{Timestamp, civil::DateTime, tz::TimeZone};
use roomkit_tools_core::ToolError;
use serde_json::Value;
use std::collections::BTreeMap;

fn condition(item: &Value) -> String {
    match item["weather"][0]["id"].as_u64() {
        Some(200..=299) => "thunderstorm",
        Some(300..=399) => "drizzle",
        Some(511) => "freezing_rain",
        Some(520..=599) => "rain_showers",
        Some(500..=519) => "rain",
        Some(600..=619) => "snow",
        Some(620..=699) => "snow_showers",
        Some(700..=799) => "fog",
        Some(800) => "clear",
        Some(801) => "mainly_clear",
        Some(802) => "partly_cloudy",
        Some(803 | 804) => "cloudy",
        _ => "unknown",
    }
    .into()
}

fn daylight(item: &Value) -> Option<bool> {
    item["weather"][0]["icon"]
        .as_str()?
        .chars()
        .last()
        .and_then(|c| match c {
            'd' => Some(true),
            'n' => Some(false),
            _ => None,
        })
}

pub(crate) async fn read(location: &str, key: &str) -> Result<WeatherResult, ToolError> {
    let hits = get(
        "https://api.openweathermap.org/geo/1.0/direct",
        &[("q", location), ("limit", "5"), ("appid", key)],
    )
    .await?;
    let place = hits
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|hit| {
            Place::parse(
                &hit["name"],
                &hit["state"],
                &hit["country"],
                &hit["lat"],
                &hit["lon"],
            )
        })
        .ok_or_else(no_place)?;
    let params = [
        ("lat", place.lat.as_str()),
        ("lon", place.lon.as_str()),
        ("appid", key),
        ("units", "metric"),
    ];
    let (now, forecast) = tokio::join!(
        get("https://api.openweathermap.org/data/2.5/weather", &params),
        tokio::time::timeout(
            std::time::Duration::from_secs(4),
            get("https://api.openweathermap.org/data/2.5/forecast", &params)
        ),
    );
    // Current weather remains usable when the forecast endpoint is unavailable.
    parse(
        place.name,
        &now?,
        &forecast.ok().and_then(Result::ok).unwrap_or(Value::Null),
    )
}

fn local(item: &Value, offset: i64) -> Option<DateTime> {
    let seconds = item["dt"].as_i64()?.checked_add(offset)?;
    Some(TimeZone::UTC.to_datetime(Timestamp::from_second(seconds).ok()?))
}

fn precipitation(item: &Value, period: &str) -> Option<f64> {
    let rain = item["rain"][period].as_f64();
    let snow = item["snow"][period].as_f64();
    rain.or(snow)
        .map(|_| rain.unwrap_or_default() + snow.unwrap_or_default())
}

pub(super) fn parse(
    location: String,
    now: &Value,
    forecast: &Value,
) -> Result<WeatherResult, ToolError> {
    let offset = now["timezone"]
        .as_i64()
        .filter(|s| (-86400..=86400).contains(s))
        .ok_or_else(malformed)?;
    let observed = local(now, offset).ok_or_else(malformed)?;
    let mut buckets = BTreeMap::new();
    let mut hourly = Vec::new();
    for item in forecast["list"].as_array().into_iter().flatten().take(40) {
        let Some(time) = local(item, offset) else {
            continue;
        };
        let Some(temp) = temperature(&item["main"]["temp"]) else {
            continue;
        };
        if time < observed {
            continue;
        }
        let day = time.date().to_string();
        let low = temperature(&item["main"]["temp_min"]).unwrap_or(temp);
        let high = temperature(&item["main"]["temp_max"]).unwrap_or(temp);
        let (entry, distance) = buckets.entry(day.clone()).or_insert_with(|| {
            (
                WeatherDay {
                    day,
                    temperature_min_c: low,
                    temperature_max_c: high,
                    condition: condition(item),
                    precipitation_mm: Some(0.0),
                },
                u8::MAX,
            )
        });
        entry.temperature_min_c = entry.temperature_min_c.min(low);
        entry.temperature_max_c = entry.temperature_max_c.max(high);
        entry.precipitation_mm = Some(
            entry.precipitation_mm.unwrap_or_default()
                + precipitation(item, "3h").unwrap_or_default(),
        );
        let noon = time.hour().abs_diff(12);
        if noon < *distance {
            *distance = noon;
            entry.condition = condition(item);
        }
        hourly.push(WeatherHour {
            time: time.strftime("%Y-%m-%dT%H:%M").to_string(),
            temperature_c: temp,
            condition: condition(item),
            is_day: daylight(item),
            precipitation_probability: item["pop"].as_f64().map(|p| (p * 100.0).round()),
        });
    }
    let main = &now["main"];
    Ok(WeatherResult {
        provider: "openweathermap".into(),
        location,
        observed_at: observed.strftime("%Y-%m-%dT%H:%M").to_string(),
        target_date: observed.date().to_string(),
        temperature_c: temperature(&main["temp"]).ok_or_else(malformed)?,
        condition: condition(now),
        is_day: daylight(now),
        apparent_temperature_c: temperature(&main["feels_like"]),
        humidity_percent: main["humidity"].as_f64(),
        wind_kph: now["wind"]["speed"].as_f64().map(|v| v * 3.6),
        precipitation_mm: precipitation(now, "1h"),
        hourly,
        daily: buckets.into_values().map(|(entry, _)| entry).collect(),
    })
}
