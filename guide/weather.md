# Weather

`get_weather` returns current conditions and local forecasts. The host chooses
one backend at construction, just as it does for [web search](web.md).
A weather request goes directly to that service, including geocoding.

## Python

```python
from roomkit_tools import GetWeather, WeatherTool
from roomkit_tools.weather import OpenMeteo, OpenWeatherMap

weather = WeatherTool(backend=OpenMeteo(), default_location="Montréal, CA")
tools = [GetWeather(weather)]  # Pass to a RoomKit channel.

async def tomorrow():
    result = await weather.get_weather(day_offset=1, language="fr")
    return result["data"]
```

To use OpenWeatherMap, supply the key from your host's credential store.

```python
def weather_for_account(api_key: str) -> WeatherTool:
    return WeatherTool(backend=OpenWeatherMap(api_key=api_key))
```

The synchronous constructor and `await WeatherTool.create(...)` both work
without network access. The host passes credentials explicitly. Neither
backend reads keys from the environment or switches services after an error.

## Rust

```rust
use roomkit_tools_weather::{GetWeatherInput, OpenMeteo, WeatherTool};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

let weather = WeatherTool::new(Arc::new(OpenMeteo::new()))
    .with_default_location("Montréal, CA")?;
let tomorrow = weather.get_weather(
    GetWeatherInput {
        day_offset: Some(1),
        language: Some("fr".into()),
        ..Default::default()
    },
    &CancellationToken::new(),
).await?;
```

For OpenWeatherMap use `WeatherTool::new(Arc::new(OpenWeatherMap::new(api_key)?))`.
Implement `WeatherBackend` to plug in another Rust service. Its `read` method
returns the full normalized reading for a city. The tool shares that reading
between dates. The Rust RoomKit adapter is `GetWeather::new(weather)`.

## Requests and results

| Argument | Meaning |
| --- | --- |
| `location` | City, optionally followed by region and country. Omitting it requires a host default. |
| `day_offset` | 0 for today, 1 for tomorrow, up to 6 where available. |
| `language` | Two-letter language for place names where supported. Defaults to `en`. |

The model cannot change the backend, key or endpoint. The selected service
receives the requested city. Treat returned place names as untrusted data.

The current reading is timestamped by `observed_at`. For a forecast, use
the `daily` record whose `day` equals `target_date`. The top-level temperature
always describes the observation. `hourly` contains remaining samples on the
requested date. All dates and times are local to the place. Temperatures use
°C, precipitation uses mm, wind uses km/h and probabilities use percentages.
The RoomKit adapter supplies the complete records in structured content and
a compact summary to the model.

- [Open-Meteo](https://open-meteo.com/en/docs) uses keyless
  [geocoding](https://open-meteo.com/en/docs/geocoding-api) and requests seven
  days with hourly forecasts. Check the provider's usage and attribution terms
  for your deployment.
- OpenWeatherMap uses [geocoding](https://openweathermap.org/api/geocoding-api),
  [current conditions](https://openweathermap.org/current) and the
  [five-day forecast](https://openweathermap.org/api/forecast5). The tool
  groups three-hour samples by local date using the reported UTC offset.
  The first and last days may be partial. Current conditions remain available
  when only the forecast endpoint fails.

Each tool caches up to 32 successful readings for ten minutes, grouped by
location and language. Concurrent requests for the same reading share the
lookup. An eight-second deadline includes geocoding. Missing cities and
unavailable forecast dates return explicit errors. Ask for a city if needed.
