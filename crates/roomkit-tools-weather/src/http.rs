//! Provider URLs are constants. Never expose a URL containing a key in diagnostics.
use crate::types::malformed;
use reqwest::Url;
use roomkit_tools_core::ToolError;
use roomkit_tools_http::{NetworkPolicy, checked_client, read_body};
use serde_json::Value;

pub(crate) async fn get(endpoint: &str, params: &[(&str, &str)]) -> Result<Value, ToolError> {
    let mut url = Url::parse(endpoint).map_err(|_| malformed())?;
    let client = checked_client(&url, &NetworkPolicy::default()).await?;
    url.query_pairs_mut().extend_pairs(params);
    let mut response = client.get(url).send().await.map_err(|_| unavailable())?;
    match response.status().as_u16() {
        200 => (),
        401 | 403 => {
            return Err(ToolError::AccessRefused(
                "weather provider denied access; check configuration".into(),
            ));
        }
        429 => {
            return Err(ToolError::LimitExceeded(
                "weather provider rate limit".into(),
            ));
        }
        _ => return Err(unavailable()),
    }
    let bytes = read_body(&mut response, 512 * 1024).await.map_err(|e| {
        if matches!(e, ToolError::Io { .. }) {
            unavailable()
        } else {
            e
        }
    })?;
    serde_json::from_slice(&bytes).map_err(|_| malformed())
}

fn unavailable() -> ToolError {
    ToolError::UnsupportedResource("weather provider unavailable".into())
}

pub(crate) struct Place {
    pub name: String,
    pub lat: String,
    pub lon: String,
}

impl Place {
    pub(crate) fn parse(
        name: &Value,
        region: &Value,
        country: &Value,
        lat: &Value,
        lon: &Value,
    ) -> Option<Self> {
        let lat = lat.as_f64().filter(|n| (-90.0..=90.0).contains(n))?;
        let lon = lon.as_f64().filter(|n| (-180.0..=180.0).contains(n))?;
        let city = name.as_str()?.trim();
        if city.is_empty() {
            return None;
        }
        let mut parts = vec![city];
        for part in [region, country].into_iter().filter_map(Value::as_str) {
            if !part.is_empty() && !parts.contains(&part) {
                parts.push(part);
            }
        }
        let name = parts
            .join(", ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        Some(Self {
            name: name.chars().take(96).collect(),
            lat: lat.to_string(),
            lon: lon.to_string(),
        })
    }
}

pub(crate) fn no_place() -> ToolError {
    ToolError::InvalidInput("city not found; ask for a city and country".into())
}
