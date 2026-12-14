# Maps and travel estimates

`get_route` returns the resolved endpoints, mode, distance in metres,
duration in seconds, provider and attribution. Supply both endpoints as
cities, landmarks or addresses. Add the town or region to help the
geocoder resolve an ambiguous place. Check the returned locations before
presenting the estimate. The tool uses the first match for each query.

## Python

```python
from roomkit_tools import GetRoute, RouteTool
from roomkit_tools.maps import GraphHopper, Osrm

routes = RouteTool(backend=Osrm())
tools = [GetRoute(routes)]

async def walk():
    response = await routes.get_route(
        "Central Station, Amsterdam, Netherlands",
        "Dam Square, Amsterdam, Netherlands",
        mode="walking",
    )
    return response["data"]


def routes_for_account(api_key: str) -> RouteTool:
    return RouteTool(backend=GraphHopper(api_key=api_key))
```

The synchronous constructor and `await RouteTool.create(backend=...)`
both work without I/O. The host chooses the backend and supplies the key.

## Rust

```rust
use roomkit_tools_maps::{GetRouteInput, Osrm, RouteTool};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

let routes = RouteTool::new(Arc::new(Osrm::new()));
let mut input = GetRouteInput::new(
    "Central Station, Amsterdam, Netherlands",
    "Dam Square, Amsterdam, Netherlands",
);
input.mode = Some("cycling".into());
let result = routes.get_route(input, &CancellationToken::new()).await?;
```

For GraphHopper, pass `Arc::new(GraphHopper::new(api_key)?)`. Hosts can
also implement `RouteBackend` for their own routing service.

## Providers and limits

- `Osrm` uses the [Photon public geocoder](https://github.com/komoot/photon#demo-server)
  for the place names and the [FOSSGIS OSRM service](https://routing.openstreetmap.de/about.html)
  for the resulting coordinates. These public servers are for occasional
  requests. The tool spaces requests to each service by at least one
  second within the process. Use a dedicated provider for higher volumes.
  Display [© OpenStreetMap contributors](https://www.openstreetmap.org/copyright)
  and a [Fix the map](https://www.openstreetmap.org/fixthemap) link.
- `GraphHopper` uses its own [geocoder](https://docs.graphhopper.com/openapi/geocoding/getgeocode)
  and [routing API](https://docs.graphhopper.com/openapi/routing/getroute).
  Configure a key for both services and the travel profiles you use.
- Choose `driving` (default), `walking` or `cycling`. The estimates exclude
  live traffic and transit. The tool has no device location access. It
  never falls back to another provider on failure.
- Each backend caches up to 32 resolved places in memory for 15 minutes.
  Give separate conversations their own backend. Geocoding and routing
  share a 12-second deadline. Treat the tool arguments and returned
  locations as private information.
