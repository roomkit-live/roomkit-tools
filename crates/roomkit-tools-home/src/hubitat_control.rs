//! Resolve labels locally and keep IDs, MCP calls and acknowledgements out of tool results.
use super::{
    ControlHomeDeviceInput, HomeChange, HomeControlBackend, HomeFuture, control_input,
    hubitat_request,
    lighting::{hubitat_hue, supports},
    parse_hubitat, unavailable,
};
use roomkit_tools_core::ToolError;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

// Hubitat can acknowledge a command before the device reports its new state.
// The private plan also supplies this schedule to the Python adapter.
const RECHECK_MS: [u64; 3] = [250, 500, 1_000];

/// A reader with separate permission for the six light and switch methods.
pub trait HubitatCommander: std::fmt::Debug + Send + Sync {
    /// Read live context on the same connection before and after sending.
    fn live_context<'a>(
        &'a self,
        arguments: Value,
        cancel: &'a CancellationToken,
    ) -> HomeFuture<'a, String>;
    /// Send the selected MCP method once. Return an error if the server rejects it.
    fn send<'a>(
        &'a self,
        method: &'a str,
        arguments: Value,
        cancel: &'a CancellationToken,
    ) -> HomeFuture<'a, ()>;
}

/// A controller bound to one selected Hubitat connection.
#[derive(Debug, Clone)]
pub struct HubitatControlBackend {
    client: Arc<dyn HubitatCommander>,
}

impl HubitatControlBackend {
    /// The host owns transport and authorization.
    pub fn new(client: Arc<dyn HubitatCommander>) -> Self {
        Self { client }
    }
}
impl HomeControlBackend for HubitatControlBackend {
    fn name(&self) -> &'static str {
        "hubitat"
    }
    fn apply<'a>(
        &'a self,
        input: &'a ControlHomeDeviceInput,
        cancel: &'a CancellationToken,
    ) -> HomeFuture<'a, HomeChange> {
        Box::pin(async move {
            let request = control_request(input)?;
            let before = self.client.live_context(request.clone(), cancel).await?;
            let plan = control_plan(input, &before)?;
            if cancel.is_cancelled() {
                return Err(ToolError::Cancelled);
            }
            self.client
                .send(
                    plan.get("method")
                        .and_then(Value::as_str)
                        .ok_or_else(unavailable)?,
                    plan.get("arguments").ok_or_else(unavailable)?.clone(),
                    cancel,
                )
                .await?;
            // Only the observation is repeatable. Keep the original IDs and filters.
            let mut delays = RECHECK_MS.into_iter();
            loop {
                let after = tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(ToolError::Cancelled),
                    result = self.client.live_context(request.clone(), cancel) => result?,
                };
                let observed = control_observation(input, &plan, &after)?;
                let Some(delay) = delays.next().filter(|_| !observed.confirmed) else {
                    return Ok(observed);
                };
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(ToolError::Cancelled),
                    () = tokio::time::sleep(Duration::from_millis(delay)) => {}
                }
            }
        })
    }
}

fn target_error() -> ToolError {
    ToolError::InvalidInput("No unique, supported home target. Ask for the exact device and room. Do not retry automatically.".into())
}

fn matches_name(expected: &str, actual: &str) -> bool {
    expected.to_lowercase()
        == actual
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
}

#[doc(hidden)]
pub fn control_request(input: &ControlHomeDeviceInput) -> Result<Value, ToolError> {
    Ok(hubitat_request(&control_input(input.clone())?.query()))
}

#[doc(hidden)]
pub fn control_plan(input: &ControlHomeDeviceInput, raw: &str) -> Result<Value, ToolError> {
    let cmd = control_input(input.clone())?;
    let query = cmd.query();
    let snapshot = parse_hubitat(&query, raw)?;
    if snapshot.truncated || snapshot.devices.is_empty() {
        return Err(target_error());
    }
    let body: Value = serde_json::from_str(raw).map_err(|_| unavailable())?;
    let rows = body
        .get("devices")
        .and_then(Value::as_array)
        .ok_or_else(unavailable)?;
    let group = cmd.all_lights == Some(true);
    let capability = if cmd.category.as_deref() == Some("switch") {
        "Switch"
    } else {
        "Light"
    };
    let mut ids = Vec::new();
    for (row, item) in rows.iter().zip(&snapshot.devices) {
        if let Some(label) = &cmd.device
            && !matches_name(label, &item.label)
        {
            continue;
        }
        if let Some(room) = &cmd.room
            && !item
                .room
                .as_deref()
                .is_some_and(|name| matches_name(room, name))
        {
            if group {
                return Err(target_error());
            }
            continue;
        }
        if row["disabled"] == true
            || !supports(row, capability)
            || (capability == "Light"
                && !item
                    .lighting
                    .as_ref()
                    .is_some_and(|light| light.supports_command(&cmd)))
        {
            return Err(target_error());
        }
        let id = row["id"]
            .as_u64()
            .filter(|id| *id > 0)
            .ok_or_else(target_error)?;
        if ids.contains(&id) {
            return Err(target_error());
        }
        ids.push(id);
    }
    if ids.is_empty() || (!group && ids.len() != 1) {
        return Err(target_error());
    }
    let method = match (group, cmd.action.as_str()) {
        (false, "on") => "hubitat_turn_on",
        (false, "off") => "hubitat_turn_off",
        (false, "set_level" | "set_color" | "set_white") => "hubitat_light_set",
        (true, "on") => "hubitat_room_turn_on",
        (true, "off") => "hubitat_room_turn_off",
        (true, "set_level" | "set_color" | "set_white") => "hubitat_room_light_set",
        _ => return Err(target_error()),
    };
    let mut arguments = if group {
        json!({"room":cmd.room})
    } else {
        json!({"deviceId":ids.first().ok_or_else(target_error)?})
    };
    let fields = arguments.as_object_mut().ok_or_else(unavailable)?;
    if let Some(level) = cmd.level {
        fields.insert("level".into(), json!(level));
        fields.insert("on".into(), json!(level > 0));
    }
    if let Some(hue) = cmd.hue {
        fields.insert("on".into(), json!(true));
        fields.insert("hue".into(), json!(hubitat_hue(hue)));
        fields.insert("saturation".into(), json!(cmd.saturation.unwrap_or(100)));
    }
    if let Some(kelvin) = cmd.kelvin {
        fields.insert("on".into(), json!(true));
        fields.insert("colorTemperature".into(), json!(kelvin));
    }
    Ok(json!({
        "method": method, "arguments": arguments, "ids": ids, "recheck_ms": RECHECK_MS
    }))
}

#[doc(hidden)]
pub fn control_observation(
    input: &ControlHomeDeviceInput,
    plan: &Value,
    raw: &str,
) -> Result<HomeChange, ToolError> {
    let cmd = control_input(input.clone())?;
    let mut snapshot = parse_hubitat(&cmd.query(), raw)?;
    let body: Value = serde_json::from_str(raw).map_err(|_| unavailable())?;
    let rows = body
        .get("devices")
        .and_then(Value::as_array)
        .ok_or_else(unavailable)?;
    let mut remaining = plan["ids"]
        .as_array()
        .filter(|ids| !ids.is_empty())
        .ok_or_else(unavailable)?
        .clone();
    let expected = if cmd.action == "off" || cmd.level == Some(0) {
        "off"
    } else {
        "on"
    };
    let mut confirmed = !snapshot.truncated;
    let mut matched = Vec::new();
    for (row, item) in rows.iter().zip(snapshot.devices) {
        let Some(index) = remaining.iter().position(|id| *id == row["id"]) else {
            if cmd.all_lights == Some(true) {
                confirmed = false;
            }
            continue;
        };
        remaining.swap_remove(index);
        confirmed &= item.state == expected;
        if cmd.hue.is_some() || cmd.kelvin.is_some() || cmd.level.is_some_and(|v| v > 0) {
            confirmed &= item
                .lighting
                .as_ref()
                .is_some_and(|light| light.confirms(&cmd));
        }
        matched.push(item);
    }
    snapshot.devices = matched;
    Ok(HomeChange {
        snapshot,
        confirmed: confirmed && remaining.is_empty(),
    })
}
