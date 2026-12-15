//! Structured capabilities and readings. Brightness and saturation use percent, hue uses degrees.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ControlHomeDeviceInput, hubitat::reading};

/// Controls reported by a light, and its latest trustworthy readings.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct LightingState {
    /// Brightness control.
    pub dimmable: bool,
    /// Hue and saturation control.
    pub color: bool,
    /// White temperature control.
    pub tunable_white: bool,
    /// Reported brightness in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<u8>,
    /// Reported color wheel angle in degrees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hue: Option<u16>,
    /// Reported saturation in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saturation: Option<u8>,
    /// Reported white temperature in kelvin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kelvin: Option<u16>,
    /// Active mode, color or white, when reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

pub(super) fn supports(row: &Value, kind: &str) -> bool {
    row["capabilities"]
        .as_array()
        .is_some_and(|caps| caps.iter().any(|v| v == kind))
}

fn number(attrs: &[Value], name: &str) -> Option<u16> {
    let raw = reading(attrs, name)?;
    let text = raw.trim_end_matches(['K', 'k', '°', '%', ' ']);
    let whole = text
        .split_once('.')
        .filter(|(_, f)| f.chars().all(|c| c == '0'))
        .map_or(text, |(v, _)| v);
    whole.parse().ok()
}

fn percent(attrs: &[Value], name: &str) -> Option<u8> {
    number(attrs, name)
        .filter(|v| *v <= 100)
        .and_then(|v| u8::try_from(v).ok())
}

pub(super) fn lighting(row: &Value, attrs: &[Value], fresh: bool) -> Option<LightingState> {
    if !supports(row, "Light") || row["disabled"] == true {
        return None;
    }
    let mut light = LightingState {
        dimmable: supports(row, "SwitchLevel") || supports(row, "ChangeLevel"),
        color: supports(row, "ColorControl"),
        tunable_white: supports(row, "ColorTemperature"),
        ..LightingState::default()
    };
    if fresh {
        if light.dimmable {
            light.level = percent(attrs, "level");
        }
        if light.color {
            light.hue = percent(attrs, "hue").map(|p| (u16::from(p) * 360 + 50) / 100);
            light.saturation = percent(attrs, "saturation");
        }
        if light.tunable_white {
            light.kelvin = number(attrs, "colorTemperature").filter(|k| *k > 0);
        }
        light.mode = match reading(attrs, "colorMode").as_deref() {
            Some(v) if v.eq_ignore_ascii_case("RGB") || v.eq_ignore_ascii_case("HS") => {
                Some("color".into())
            }
            Some(v) if v.eq_ignore_ascii_case("CT") => Some("white".into()),
            _ => None,
        };
    }
    Some(light)
}

// Convert to Hubitat's integral position around the hue wheel.
pub(super) fn hubitat_hue(degrees: u16) -> u16 {
    ((degrees % 360) * 100 + 180) / 360
}

impl LightingState {
    pub(super) fn supports_command(&self, cmd: &ControlHomeDeviceInput) -> bool {
        (cmd.level.is_none() || self.dimmable)
            && (cmd.hue.is_none() || self.color)
            && (cmd.kelvin.is_none() || self.tunable_white)
    }

    pub(super) fn confirms(&self, cmd: &ControlHomeDeviceInput) -> bool {
        if let Some(level @ 1..=100) = cmd.level
            && self.level != Some(level)
        {
            return false;
        }
        if let Some(hue) = cmd.hue {
            // Hubitat rounds to one percent. Zero and 100 are the same hue.
            let Some(angle) = self.hue else {
                return false;
            };
            let delta = hubitat_hue(angle).abs_diff(hubitat_hue(hue));
            return self.color
                && self.mode.as_deref() != Some("white")
                && (delta <= 1 || delta >= 99)
                && self
                    .saturation
                    .is_some_and(|sat| sat.abs_diff(cmd.saturation.unwrap_or(100)) <= 1);
        }
        if let Some(kelvin) = cmd.kelvin {
            return self.tunable_white
                && self.mode.as_deref() != Some("color")
                && self
                    .kelvin
                    .is_some_and(|actual| actual.abs_diff(kelvin) <= 50);
        }
        true
    }
}
