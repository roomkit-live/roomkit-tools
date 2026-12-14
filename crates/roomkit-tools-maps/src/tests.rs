use super::*;
use crate::places::{Place, Places};
use serde_json::json;

fn start() -> Place {
    osrm::parse_place(&json!({"features":[{"properties":{"name":"Harbour","city":"Portland","country":"USA"},"geometry":{"coordinates":[-70.2,43.6]}}]})).unwrap()
}

fn end() -> Place {
    graphhopper::parse_place(
        &json!({"hits":[{"point":{"lat":44.3,"lng":-69.8},"name":"Augusta","state":"Maine"}]}),
    )
    .unwrap()
}

#[test]
fn both_providers_return_the_same_units_and_coordinate_order() {
    let endpoint = osrm::endpoint(&start(), &end(), "cycling");
    assert!(endpoint.ends_with("/routed-bike/route/v1/bike/-70.2,43.6;-69.8,44.3"));
    assert!(osrm::endpoint(&start(), &end(), "walking").contains("/routed-foot/"));
    let a = osrm::parse(
        start(),
        end(),
        "driving",
        &json!({"code":"Ok","routes":[{"duration":3720.5,"distance":95100.0}]}),
    )
    .unwrap();
    let b = graphhopper::parse(
        start(),
        end(),
        "driving",
        &json!({"paths":[{"time":3_720_500,"distance":95100.0}]}),
    )
    .unwrap();
    assert_eq!(a.origin, "Harbour, Portland, USA");
    assert_eq!(a.destination, "Augusta, Maine");
    assert!((a.duration_seconds - b.duration_seconds).abs() < f64::EPSILON);
    assert!((a.distance_meters - b.distance_meters).abs() < f64::EPSILON);
    assert_eq!(b.mode, "driving");
    assert_eq!(b.provider, "graphhopper");
}

#[test]
fn malformed_responses_and_missing_routes_never_produce_an_estimate() {
    assert!(osrm::parse_place(&json!({"features":[]})).is_err());
    assert!(
        osrm::parse_place(
            &json!({"features":[{"properties":{"name":"Test"},"geometry":{"coordinates":[1,91]}}]})
        )
        .is_err()
    );
    assert!(graphhopper::parse_place(&json!({"hits":[{"name":"X"}]})).is_err());
    assert!(start().distinct(&start()).is_err());
    for data in [
        json!({"code":"NoRoute"}),
        json!({"code":"Ok","routes":[]}),
        json!({"code":"Ok","routes":[{"distance":-10,"duration":10}]}),
    ] {
        assert!(osrm::parse(start(), end(), "walking", &data).is_err());
    }
    assert!(
        graphhopper::parse(
            start(),
            end(),
            "driving",
            &json!({"paths":[{"distance":10}]})
        )
        .is_err()
    );
}

#[tokio::test]
async fn cached_places_are_private_and_failures_are_not_cached() {
    let cache = Places::default();
    assert!(
        cache
            .resolve("A", async { Err(malformed()) })
            .await
            .is_err()
    );
    let a = cache.resolve("A", async { Ok(start()) }).await.unwrap();
    assert_eq!(
        cache
            .resolve("a", async { Err(malformed()) })
            .await
            .unwrap()
            .name,
        a.name
    );
    assert!(
        Places::default()
            .resolve("a", async { Err(malformed()) })
            .await
            .is_err()
    );
}

#[derive(Debug)]
struct Fake;

impl RouteBackend for Fake {
    fn name(&self) -> &'static str {
        "test"
    }
    fn route<'a>(
        &'a self,
        origin: &'a str,
        destination: &'a str,
        mode: &'a str,
        _: &'a CancellationToken,
    ) -> RouteFuture<'a> {
        assert_eq!((origin, destination, mode), ("A", "B", "driving"));
        Box::pin(async move { places::estimate(self.name(), start(), end(), mode, 100.0, 20.0) })
    }
}

#[tokio::test]
async fn validate_before_lookup_and_bound_external_backends() {
    let tool = RouteTool::new(Arc::new(Fake));
    let c = CancellationToken::new();
    let input = GetRouteInput::new(" A ", "B");
    let result = tool.get_route(input.clone(), &c).await.unwrap();
    assert_eq!(result.text, serde_json::to_string(&result.data).unwrap());
    assert!(
        tool.get_route(GetRouteInput::new("", "B"), &c)
            .await
            .is_err()
    );
    assert!(
        tool.get_route(GetRouteInput::new("A", "a"), &c)
            .await
            .is_err()
    );
    let mut bad = input.clone();
    bad.mode = Some("unknown".into());
    assert!(tool.get_route(bad, &c).await.is_err());
    c.cancel();
    assert!(matches!(
        tool.get_route(input, &c).await,
        Err(ToolError::Cancelled)
    ));
    assert!(matches!(
        Osrm::new().route("A", "B", "cycling", &c).await,
        Err(ToolError::Cancelled)
    ));
    assert!(
        !format!("{:?}", GraphHopper::new("private-key".into()).unwrap()).contains("private-key")
    );
}

#[test]
fn explicit_cities_prefer_municipalities_and_landmarks_still_work() {
    for city in [
        "Quebec City, Quebec, Canada",
        "New York City",
        "kansas city",
    ] {
        assert!(osrm::search_params(city).contains(&("layer", "city")));
    }
    for address in [
        "Quebec City Airport, Canada",
        "City Hall, Vancouver",
        "Portland",
    ] {
        assert!(!osrm::search_params(address).contains(&("layer", "city")));
    }
}
