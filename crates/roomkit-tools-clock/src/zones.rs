//! Resolve names locally. Never guess a fixed offset for an unknown zone.
use crate::{ClockBackend, invalid};
use jiff::{
    Timestamp,
    civil::Date,
    tz::{self, TimeZone},
};
use roomkit_tools_core::ToolError;
use schemars::JsonSchema;
use serde::Serialize;

/// One civil reading at the shared instant.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct ClockReading {
    /// A place or the resolved zone's city.
    pub location: String,
    /// IANA identifier.
    pub timezone: String,
    /// Local YYYY-MM-DD.
    pub date: String,
    /// Local HH:MM:SS.
    pub time: String,
    /// Signed UTC offset at this instant.
    pub utc_offset: String,
    /// Difference in calendar days from the reference date.
    pub day_offset: i32,
}

pub(super) struct Zone {
    pub tz: TimeZone,
    pub id: String,
    pub label: String,
}

fn key(text: &str) -> String {
    text.to_lowercase()
        .replace([' ', '_'], "")
        .replace('é', "e")
        .replace('ã', "a")
}

fn city(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

// Cities whose common English name is not the last component of a zone ID.
fn alias(name: &str) -> Option<&'static str> {
    Some(match name {
        "utc" | "gmt" => "UTC",
        "montreal" | "ottawa" | "quebeccity" => "America/Toronto",
        "boston" | "miami" | "washingtondc" | "newyorkcity" => "America/New_York",
        "sanfrancisco" | "seattle" | "sandiego" => "America/Los_Angeles",
        "dallas" | "houston" => "America/Chicago",
        "buenosaires" => "America/Argentina/Buenos_Aires",
        "indianapolis" => "America/Indiana/Indianapolis",
        "louisville" => "America/Kentucky/Louisville",
        "calgary" => "America/Edmonton",
        "beijing" | "shenzhen" => "Asia/Shanghai",
        "mumbai" | "newdelhi" | "delhi" => "Asia/Kolkata",
        "osaka" | "kyoto" => "Asia/Tokyo",
        "manchester" => "Europe/London",
        "munich" | "frankfurt" => "Europe/Berlin",
        "lyon" | "marseille" => "Europe/Paris",
        "milan" => "Europe/Rome",
        "barcelona" => "Europe/Madrid",
        _ => return None,
    })
}

fn unknown() -> ToolError {
    invalid("Unknown or ambiguous place. Ask for the city and region or supply an IANA time zone.")
}

impl Zone {
    pub(super) fn resolve(text: Option<&str>, clock: &dyn ClockBackend) -> Result<Self, ToolError> {
        let name = text.unwrap_or_default().trim();
        if name.is_empty() || name.eq_ignore_ascii_case("local") {
            let id = clock.timezone().ok_or_else(|| {
                ToolError::UnsupportedResource(
                    "Local zone unavailable. Supply an IANA time zone.".into(),
                )
            })?;
            return Self::named(&id, None);
        }
        if name.len() > 96 || name.chars().any(char::is_control) {
            return Err(unknown());
        }
        if name.contains('/') {
            return Self::named(name, None);
        }
        let target = key(name);
        if let Some(id) = alias(&target) {
            return Self::named(id, Some(name));
        }
        let mut matches = tz::db().available().filter(|id| {
            let id = id.as_str();
            id.contains('/') && !id.starts_with("Etc/") && key(city(id)) == target
        });
        let id = matches.next().ok_or_else(unknown)?;
        if matches.next().is_some() {
            return Err(unknown());
        }
        Self::named(id.as_str(), None)
    }

    fn named(id: &str, label: Option<&str>) -> Result<Self, ToolError> {
        let tz = TimeZone::get(id).map_err(|_| unknown())?;
        let id = tz.iana_name().unwrap_or(id).to_owned();
        let label = label.unwrap_or_else(|| city(&id)).replace('_', " ");
        Ok(Self { tz, id, label })
    }

    pub(super) fn read(&self, at: Timestamp, reference: Date) -> Result<ClockReading, ToolError> {
        let dt = self.tz.to_datetime(at);
        let days = dt
            .date()
            .since(reference)
            .map_err(|_| unknown())?
            .get_days();
        Ok(ClockReading {
            location: self.label.clone(),
            timezone: self.id.clone(),
            date: dt.date().to_string(),
            time: dt.strftime("%H:%M:%S").to_string(),
            utc_offset: at
                .to_zoned_datetime(self.tz.clone())
                .strftime("%:z")
                .to_string(),
            day_offset: days,
        })
    }
}
