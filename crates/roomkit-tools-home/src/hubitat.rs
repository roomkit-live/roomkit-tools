//! Translate just the live-context read. The host owns transport and credentials.
use super::{
    DeviceState, GetHomeStatusInput, HomeBackend, HomeFuture, HomeSnapshot, MAX_ITEMS, unavailable,
};
use roomkit_tools_core::ToolError;
use serde_json::{Value, json};
use std::{fmt, sync::Arc};
use tokio_util::sync::CancellationToken;

/// A host callback bound to the Hubitat MCP live-context read.
pub trait HubitatReader: fmt::Debug + Send + Sync {
    /// Pass these arguments to `hubitat_get_live_context` and return its text content.
    fn live_context<'a>(
        &'a self,
        arguments: Value,
        cancel: &'a CancellationToken,
    ) -> HomeFuture<'a, String>;
}

/// Read a Hubitat hub through the host's existing MCP connection.
#[derive(Debug, Clone)]
pub struct HubitatMcpBackend {
    reader: Arc<dyn HubitatReader>,
}

impl HubitatMcpBackend {
    /// Bind the live-context reader.
    pub fn new(reader: Arc<dyn HubitatReader>) -> Self {
        Self { reader }
    }
}

impl HomeBackend for HubitatMcpBackend {
    fn name(&self) -> &'static str {
        "hubitat"
    }
    fn read<'a>(
        &'a self,
        query: &'a GetHomeStatusInput,
        cancel: &'a CancellationToken,
    ) -> HomeFuture<'a, HomeSnapshot> {
        Box::pin(async move {
            let raw = self
                .reader
                .live_context(hubitat_request(query), cancel)
                .await?;
            parse_hubitat(query, &raw)
        })
    }
}

fn filter(category: &str) -> (&'static str, &'static str) {
    match category {
        "light" => ("Light", "switch"),
        "switch" => ("Switch", "switch"),
        "temperature" => ("TemperatureMeasurement", "temperature"),
        "humidity" => ("RelativeHumidityMeasurement", "humidity"),
        "thermostat" => ("Thermostat", "temperature"),
        "motion" => ("MotionSensor", "motion"),
        "contact" => ("ContactSensor", "contact"),
        "shade" => ("WindowShade", "windowShade"),
        _ => ("", ""),
    }
}

const READINGS: [&str; 10] = [
    "switch",
    "level",
    "temperature",
    "humidity",
    "thermostatMode",
    "thermostatSetpoint",
    "motion",
    "contact",
    "windowShade",
    "position",
];

#[doc(hidden)]
pub fn hubitat_request(query: &GetHomeStatusInput) -> Value {
    let mut args = serde_json::Map::new();
    args.insert("includeAttributes".into(), json!(true));
    args.insert("pageSize".into(), json!(MAX_ITEMS));
    let mut attributes = READINGS.to_vec();
    if matches!(query.category.as_deref(), None | Some("light" | "switch")) {
        attributes.extend(["hue", "saturation", "colorTemperature", "colorMode"]);
    }
    args.insert("attributeNames".into(), json!(attributes));
    if let Some(room) = &query.room {
        args.insert("room".into(), json!(room));
    }
    if let Some(device) = &query.device {
        args.insert("query".into(), json!(device));
    }
    if let Some(category) = &query.category {
        args.insert("capability".into(), json!(filter(category).0));
    }
    if query.only_on == Some(true) {
        args.insert("onlyOn".into(), json!(true));
    }
    Value::Object(args)
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) | Value::String(_) => None,
    }
}

pub(super) fn reading(attrs: &[Value], key: &str) -> Option<String> {
    let attr = attrs.iter().find(|item| item["name"] == key)?;
    let value = scalar(&attr["value"])?;
    let unit = attr["unit"].as_str().unwrap_or("").trim();
    let suffix = match (key, unit) {
        ("level" | "humidity" | "position", "") => "%",
        _ => unit,
    };
    Some(if value.ends_with(suffix) {
        value
    } else {
        format!("{value}{suffix}")
    })
}

fn device(row: &Value, primary: &str) -> Result<DeviceState, ToolError> {
    let label = ["displayName", "label", "name"]
        .iter()
        .find_map(|key| scalar(&row[*key]))
        .ok_or_else(unavailable)?;
    let room = scalar(&row["roomName"]);
    let attrs = match &row["attributes"] {
        Value::Null => &[][..],
        Value::Array(values) => values.as_slice(),
        Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => {
            return Err(unavailable());
        }
    };
    let mut values = READINGS
        .iter()
        .filter_map(|key| reading(attrs, key).map(|v| (*key, v)))
        .collect::<Vec<_>>();
    let selected = if primary.is_empty() {
        (!values.is_empty()).then_some(0)
    } else {
        values.iter().position(|(k, _)| *k == primary)
    };
    let mut state = selected.map_or_else(|| "Unknown".to_owned(), |index| values.remove(index).1);
    if row["disabled"] == true {
        state = "Unavailable".into();
        values.clear();
    } else if row["status"]
        .as_str()
        .is_some_and(|v| v.eq_ignore_ascii_case("inactive"))
    {
        // Hubitat may retain a valid last reading for an inactive device.
        // Never present a cached switch value as a confirmed current state.
        if state != "Unknown" {
            state = format!("{state} (stale)");
        }
        values.clear();
    }
    let detail = (!values.is_empty()).then(|| {
        values
            .into_iter()
            .map(|(k, v)| format!("{k} {v}"))
            .collect::<Vec<_>>()
            .join(" · ")
    });
    Ok(DeviceState {
        label,
        room,
        lighting: super::lighting::lighting(row, attrs, matches!(state.as_str(), "on" | "off")),
        state,
        detail,
    })
}

#[doc(hidden)]
pub fn parse_hubitat(query: &GetHomeStatusInput, raw: &str) -> Result<HomeSnapshot, ToolError> {
    if raw.len() > 1_048_576 {
        return Err(unavailable());
    }
    let body: Value = serde_json::from_str(raw).map_err(|_| unavailable())?;
    let rows = body
        .get("devices")
        .and_then(Value::as_array)
        .ok_or_else(unavailable)?;
    let primary = query.category.as_deref().map_or("", |s| filter(s).1);
    let devices = rows
        .iter()
        .take(MAX_ITEMS)
        .map(|row| device(row, primary))
        .collect::<Result<Vec<_>, _>>()?;
    let truncated = rows.len() > MAX_ITEMS
        || body
            .get("nextCursor")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
        || body
            .get("totalCount")
            .and_then(Value::as_u64)
            .is_some_and(|n| n > rows.len() as u64);
    Ok(HomeSnapshot { devices, truncated })
}
