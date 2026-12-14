# World time and calendar dates

Clock tools use the bundled time zone database and work offline. The host
chooses the clock. A request cannot replace the clock or set the machine's time.

| Tool | Question | Arguments |
| --- | --- | --- |
| `get_current_time` | What time is it now in these cities? | Optional `timezone` and up to three more places in `compare` |
| `get_date_info` | Which day, ISO week and quarter is it? | Optional `date` and `timezone` |
| `convert_time` | What time is this appointment in another city? | `time` in 24-hour HH:MM, `from_timezone`, `to_timezone`, optional `date` |

Use IANA IDs such as `Asia/Tokyo` for precise lookups. The tools also
accept `local`, city names in the zone database and a small set of aliases.
This is not a general geocoder. If a place cannot be resolved, ask for a
region and supply the appropriate IANA zone. Avoid ambiguous abbreviations.

The date may be `YYYY-MM-DD`, `today`, `tomorrow` or `yesterday`. By default,
the tools use today's date in the requested zone, or the source zone for a
conversion. When a wall time is skipped or repeated at a clock change, the
tool rejects it. Ask for a different local time or an unambiguous UTC instant.

## Python

```python
from roomkit_tools import (
    ConvertTime, ConvertTimeTool, CurrentTimeTool, DateInfoTool, GetCurrentTime, GetDateInfo,
)
from roomkit_tools.clock import SystemClock

clock = SystemClock()
current = CurrentTimeTool(backend=clock)
dates = DateInfoTool(backend=clock)
convert = ConvertTimeTool(backend=clock)
tools = [GetCurrentTime(current), GetDateInfo(dates), ConvertTime(convert)]


async def examples():
    cities = await current.get_current_time("Montreal", compare=["Paris", "Tokyo"])
    calendar = await dates.get_date_info("2025-12-31", timezone="America/Toronto")
    meeting = await convert.convert_time("14:00", "Montreal", "Paris", date="2026-03-10")
    return cities["data"], calendar["data"], meeting["data"]
```

## Rust

```rust
use roomkit_tools_clock::{ConvertTimeInput, ConvertTimeTool, SystemClock};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

let convert = ConvertTimeTool::new(Arc::new(SystemClock::new()));
let mut request = ConvertTimeInput::new("14:00", "America/Toronto", "Europe/Paris");
request.date = Some("2026-03-10".into());
let result = convert.convert_time(request, &CancellationToken::new()).await?;
assert_eq!(result.data.destination.time, "19:00:00");
```

Implement `ClockBackend` in either language to supply a different time
source, a user's default zone or a deterministic test clock. Provide
`unix_timestamp()` in whole seconds and `timezone()` as an optional IANA ID.
No host profile or coordinates are needed.

## Reading the results

- Current time returns `primary`, `compare`, `utc` and `unix_timestamp`. All
  readings are for the same instant. The first city is the reference for a
  group. A single city uses the host's date as reference when available.
- Date information returns the resolved date, weekday, ISO week and week
  year, quarter, weekend flag, location and zone. The ISO week year can
  differ from the calendar year near New Year.
- A conversion returns `source`, `destination` and `utc`. The destination's
  `day_offset` is relative to the source date. Keep this instant fixed on
  display. Use a running clock only for current time requests.
