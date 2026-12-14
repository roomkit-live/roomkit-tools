//! Per-backend geocoding cache. Never persist locations.
use crate::{RouteResult, malformed, no_route, validate_metrics};
use roomkit_tools_core::ToolError;
use serde_json::Value;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

#[derive(Clone)]
pub(crate) struct Place {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

impl Place {
    pub(crate) fn parse(properties: &Value, lat: &Value, lon: &Value) -> Result<Self, ToolError> {
        let lat = lat
            .as_f64()
            .filter(|v| (-90.0..=90.0).contains(v))
            .ok_or_else(malformed)?;
        let lon = lon
            .as_f64()
            .filter(|v| (-180.0..=180.0).contains(v))
            .ok_or_else(malformed)?;
        let mut parts = Vec::new();
        for key in ["name", "housenumber", "street", "city", "state", "country"] {
            if let Some(s) = properties[key]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && !parts.contains(&s)
            {
                parts.push(s);
            }
        }
        let name = parts
            .join(", ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(malformed());
        }
        Ok(Self {
            name: name.chars().take(96).collect(),
            lat,
            lon,
        })
    }

    pub(crate) fn distinct(&self, other: &Self) -> Result<(), ToolError> {
        if self.lat.to_bits() == other.lat.to_bits() && self.lon.to_bits() == other.lon.to_bits() {
            return Err(no_route());
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Places(Mutex<VecDeque<(String, Instant, Place)>>);

impl Places {
    pub(crate) async fn resolve(
        &self,
        name: &str,
        lookup: impl Future<Output = Result<Place, ToolError>>,
    ) -> Result<Place, ToolError> {
        let key = name.to_lowercase();
        let mut cache = self.0.lock().await;
        cache.retain(|(_, start, _)| start.elapsed() < Duration::from_mins(15));
        if let Some((_, _, place)) = cache.iter().find(|(k, _, _)| *k == key) {
            return Ok(place.clone());
        }
        let place = lookup.await?;
        if cache.len() == 32 {
            cache.pop_front();
        }
        cache.push_back((key, Instant::now(), place.clone()));
        Ok(place)
    }
}

pub(crate) fn first<'a>(data: &'a Value, key: &str) -> Result<&'a Value, ToolError> {
    data[key]
        .as_array()
        .ok_or_else(malformed)?
        .first()
        .ok_or_else(|| {
            ToolError::InvalidInput("Place not found. Ask for a city, region or country.".into())
        })
}

pub(crate) fn estimate(
    provider: &str,
    origin: Place,
    destination: Place,
    mode: &str,
    distance: f64,
    seconds: f64,
) -> Result<RouteResult, ToolError> {
    validate_metrics(distance, seconds)?;
    Ok(RouteResult {
        provider: provider.into(),
        origin: origin.name,
        destination: destination.name,
        mode: mode.into(),
        distance_meters: distance,
        duration_seconds: seconds,
        attribution: "© OpenStreetMap contributors".into(),
    })
}
