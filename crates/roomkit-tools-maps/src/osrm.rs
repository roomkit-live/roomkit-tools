//! Low-volume Photon geocoding and FOSSGIS OSRM routing.
use crate::{
    RouteBackend, RouteFuture, RouteResult, bounded,
    http::{Throttle, get},
    malformed, no_route,
    places::{Place, Places, estimate, first},
    validate,
};
use roomkit_tools_core::ToolError;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

// Shared across tools and sessions, including concurrent runs by one host.
static PHOTON: Throttle = Throttle::const_new(None);
static OSRM: Throttle = Throttle::const_new(None);

/// Public Photon and OSRM services for occasional requests without a key.
#[derive(Default)]
pub struct Osrm {
    places: Places,
}

impl std::fmt::Debug for Osrm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Osrm").finish_non_exhaustive()
    }
}

impl Osrm {
    /// Construct without I/O.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    async fn lookup(&self, from: &str, to: &str, mode: &str) -> Result<RouteResult, ToolError> {
        let (from, to) = validate(from, to, mode)?;
        let start = self.places.resolve(&from, geocode(&from)).await?;
        let end = self.places.resolve(&to, geocode(&to)).await?;
        start.distinct(&end)?;
        let endpoint = endpoint(&start, &end, mode);
        let data = get(
            &endpoint,
            &[("overview", "false"), ("steps", "false")],
            Some(&OSRM),
        )
        .await?;
        parse(start, end, mode, &data)
    }
}

impl RouteBackend for Osrm {
    fn name(&self) -> &'static str {
        "osrm"
    }
    fn route<'a>(
        &'a self,
        origin: &'a str,
        destination: &'a str,
        mode: &'a str,
        cancel: &'a CancellationToken,
    ) -> RouteFuture<'a> {
        Box::pin(bounded(self.lookup(origin, destination, mode), cancel))
    }
}

pub(super) fn search_params(query: &str) -> Vec<(&str, &str)> {
    let mut params = vec![("q", query), ("limit", "1")];
    // An explicit city name can otherwise rank an airport or a shop
    // containing the same words above the municipality itself.
    let place = query.split_once(',').map_or(query, |(name, _)| name);
    if place.trim().to_ascii_lowercase().ends_with(" city") {
        params.push(("layer", "city"));
    }
    params
}

async fn geocode(query: &str) -> Result<Place, ToolError> {
    let data = get(
        "https://photon.komoot.io/api/",
        &search_params(query),
        Some(&PHOTON),
    )
    .await?;
    parse_place(&data)
}

pub(super) fn parse_place(data: &Value) -> Result<Place, ToolError> {
    let hit = first(data, "features")?;
    let coords = hit["geometry"].get("coordinates").ok_or_else(malformed)?;
    Place::parse(&hit["properties"], &coords[1], &coords[0])
}

pub(super) fn endpoint(start: &Place, end: &Place, mode: &str) -> String {
    let profile = match mode {
        "walking" => "routed-foot/route/v1/foot",
        "cycling" => "routed-bike/route/v1/bike",
        _ => "routed-car/route/v1/driving",
    };
    format!(
        "https://routing.openstreetmap.de/{profile}/{},{};{},{}",
        start.lon, start.lat, end.lon, end.lat
    )
}

pub(super) fn parse(
    start: Place,
    end: Place,
    mode: &str,
    data: &Value,
) -> Result<RouteResult, ToolError> {
    match data["code"].as_str() {
        Some("Ok") => (),
        Some("NoRoute" | "NoSegment") => return Err(no_route()),
        _ => return Err(malformed()),
    }
    let path = data["routes"].get(0).ok_or_else(malformed)?;
    estimate(
        "osrm",
        start,
        end,
        mode,
        path["distance"].as_f64().ok_or_else(malformed)?,
        path["duration"].as_f64().ok_or_else(malformed)?,
    )
}
