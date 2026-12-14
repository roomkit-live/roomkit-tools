//! `GraphHopper` geocoding and routing using a host-provided key.
use crate::{
    RouteBackend, RouteFuture, RouteResult, bounded,
    http::get,
    malformed,
    places::{Place, Places, estimate, first},
    validate,
};
use roomkit_tools_core::ToolError;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// `GraphHopper` Directions API.
pub struct GraphHopper {
    api_key: String,
    places: Places,
}

impl std::fmt::Debug for GraphHopper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphHopper").finish_non_exhaustive()
    }
}

impl GraphHopper {
    /// Construct without I/O.
    ///
    /// # Errors
    /// Rejects an empty API key.
    pub fn new(api_key: String) -> Result<Self, ToolError> {
        if api_key.trim().is_empty() {
            return Err(ToolError::InvalidInput(
                "GraphHopper needs an API key".into(),
            ));
        }
        Ok(Self {
            api_key,
            places: Places::default(),
        })
    }

    async fn geocode(&self, query: &str) -> Result<Place, ToolError> {
        let data = get(
            "https://graphhopper.com/api/1/geocode",
            &[("q", query), ("limit", "1"), ("key", &self.api_key)],
            None,
        )
        .await?;
        parse_place(&data)
    }

    async fn lookup(&self, from: &str, to: &str, mode: &str) -> Result<RouteResult, ToolError> {
        let (from, to) = validate(from, to, mode)?;
        let start = self.places.resolve(&from, self.geocode(&from)).await?;
        let end = self.places.resolve(&to, self.geocode(&to)).await?;
        start.distinct(&end)?;
        let profile = match mode {
            "walking" => "foot",
            "cycling" => "bike",
            _ => "car",
        };
        let data = get(
            "https://graphhopper.com/api/1/route",
            &[
                ("point", &format!("{},{}", start.lat, start.lon)),
                ("point", &format!("{},{}", end.lat, end.lon)),
                ("profile", profile),
                ("calc_points", "false"),
                ("instructions", "false"),
                ("key", &self.api_key),
            ],
            None,
        )
        .await?;
        parse(start, end, mode, &data)
    }
}

impl RouteBackend for GraphHopper {
    fn name(&self) -> &'static str {
        "graphhopper"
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

pub(super) fn parse_place(data: &Value) -> Result<Place, ToolError> {
    let hit = first(data, "hits")?;
    let point = &hit["point"];
    Place::parse(hit, &point["lat"], &point["lng"])
}

pub(super) fn parse(
    start: Place,
    end: Place,
    mode: &str,
    data: &Value,
) -> Result<RouteResult, ToolError> {
    let path = data["paths"].get(0).ok_or_else(malformed)?;
    estimate(
        "graphhopper",
        start,
        end,
        mode,
        path["distance"].as_f64().ok_or_else(malformed)?,
        path["time"].as_f64().ok_or_else(malformed)? / 1000.0,
    )
}
