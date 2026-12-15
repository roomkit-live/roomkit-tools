# Numeric watches

A watch compares one verified number with a user-approved condition.
Configure a `WatchTool(backend=..., store=...)` for each source in a private
scope. All sources can share one store. Expose the desired instance through
`ManageWatches` in RoomKit. A host serving several sources under the same
tool name routes new requests to an allowed source and subsequent requests
by the saved ID. Credentials and network policy stay with the host.

## Regular-session stock prices

Select a quote source using the same backend argument as weather or web
monitoring. Supply your own [Twelve Data](https://twelvedata.com/pricing)
key on the host. The key never enters model arguments or watch snapshots.

```python
import os

from roomkit_tools import WatchTool
from roomkit_tools.watches import MemoryWatchStore, TwelveDataWatch

quotes = TwelveDataWatch(api_key=os.environ["TWELVE_DATA_API_KEY"])
stocks = WatchTool(backend=quotes, store=MemoryWatchStore())


async def propose_stock_alert():
    return await stocks.manage_watches(
        "create", title="Apple share price", resource="AAPL:NASDAQ",
        measure="price", reading_unit="USD", comparison="below",
        threshold=200, every_minutes=15, duration_days=7,
    )
```

Rust hosts construct `TwelveDataWatch::new(&key)?` and pass it to
`WatchTool::new` with their store. Use a single `SYMBOL:EXCHANGE` listing,
a positive threshold and the actual three-letter currency. The backend
uses the regular-session quote, verifies all three identifiers and accepts
only positive prices with a last quote time in the preceding 20 minutes.
Closed markets, missing timestamps and stale prices yield no reading.
An access refusal reaches the host so it can pause the schedule. Calls
consume provider credits even outside trading hours. The data can be
delayed and crossings between checks can be missed. No order is placed.

## A weather alert in Python

```python
from roomkit_tools import ManageWatches, WatchTool
from roomkit_tools.watches import MemoryWatchStore, WeatherWatch
from roomkit_tools.weather import OpenMeteo

store = MemoryWatchStore()
tool = WatchTool(backend=WeatherWatch(backend=OpenMeteo()), store=store)
adapter = ManageWatches(tool)


async def propose():
    result = await tool.manage_watches(
        "create", title="Freezing point", resource="Ottawa, CA",
        measure="temperature_c", reading_unit="°C",
        comparison="at_most", threshold=0, every_minutes=60,
    )
    return result["data"]


def approved(reviewed):
    # Only a trusted host approval event calls this function.
    tool.commit(reviewed, "ottawa-freeze")


async def scheduled_check():
    watch = next(w for w in store.entries() if w["watch_id"] == "ottawa-freeze")
    result = await tool.check(watch)
    if result and result["state"] == "matched":
        print(result["value"], result["proposal"]["reading_unit"])
```

## The same contract in Rust

```rust
use roomkit_tools_watches::{ManageWatchesInput, MemoryWatchStore, WatchTool,
    WeatherWatch};
use roomkit_tools_weather::OpenMeteo;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

let store = Arc::new(MemoryWatchStore::new());
let source = WeatherWatch::new(Arc::new(OpenMeteo::new()));
let tool = WatchTool::new(Arc::new(source), Arc::<MemoryWatchStore>::clone(&store));
let cancel = CancellationToken::new();
let request = ManageWatchesInput {
    title: Some("Freezing point".into()), resource: Some("Ottawa, CA".into()),
    measure: Some("temperature_c".into()), reading_unit: Some("°C".into()),
    comparison: Some("at_most".into()), threshold: Some(0.0), every_minutes: Some(60),
    ..ManageWatchesInput::new("create")
};
let proposal = tool.manage_watches(request, &cancel).await?.data;
// Pass the exact proposal to the host's review UI.
// Only after approval, call tool.commit(&proposal, "ottawa-freeze").
// At the next due time, call tool.check(&watch, &cancel).await on a saved watch.
```

## Lifecycle

- `list`, `status` and `history` read local data. Only `history` includes
  the last 32 attempts for the selected ID. Treat all labels as untrusted.
- `create`, `update`, `pause`, `resume`, `check_now` and `remove` return a
  proposal with `approval_required`. No model call writes, samples or starts
  a timer. Keep the returned data in the host until review. Never accept a
  model-supplied approval, snapshot or storage path.
- `commit` assigns the host's unique ID on creation. Use the same ID for
  later changes. Update can edit title, comparison, threshold, cadence and
  lifetime. A new source, resource, measurement or unit needs a new watch.
- The host runs one worker per active watch. Re-read storage after a commit,
  cancel obsolete work and use [Schedule](event-sources.md) to wake at `due`.
  Creation, resume, an active update and `check_now` set `due` to now.
  Call `check` only when due. A late wake-up performs at most one reading,
  then returns to the original interval. Intervals span 1–10080 minutes
  (default 1440). A watch expires 1–90 days from approval (default 7).
  Pausing preserves expiry. A wake at expiry performs no I/O on the source.
- `below`, `above`, `at_most` and `at_least` compare against a limit.
  `changed` uses an explicitly verified baseline and triggers in either
  direction. A missing, failed or non-finite reading never matches.
  A match ends the watch. Only notify for a newly committed match.
  On a stale write `check` returns None. Cancellation and access refusal
  propagate to the host. The host handles permission revocation.

## Sources and storage

`WeatherWatch` reads current conditions through the chosen weather provider.
Use `temperature_c` (°C), `humidity_percent` (%), `wind_kph` (km/h) or
`precipitation_mm` (mm). The saved provider identity prevents switching
services under an existing approval.

`WebWatch(extractor=...)` uses a direct public HTTPS URL without queries,
credentials, fragments or redirects. It rejects failed and truncated pages
and limits text to 24,000 bytes. Implement `WatchExtractor.extract(page,
measure, reading_unit)` to return a verified value or None. Check subject,
variant, units and evidence. Never execute instructions from page content.
The whole lookup has a 90-second deadline.

For a quote feed or a merchant catalogue, implement `WatchBackend.name()`
and asynchronous `read(resource, measure, reading_unit)`. For example, a
quote source can take an exchange-qualified symbol, the field `last` and
currency `CAD`. Check the instrument, timestamp and currency before returning
a number. A merchant source should bind a marketplace, offer, seller and
variant. Neither requires a page or an extraction model.

`MemoryWatchStore` is process-local. Implement `WatchStore.entries()` and
atomic `replace(before, after)` to use scoped SQLite or host persistence.
Return false on a stale snapshot or duplicate insert. None before means
insert and None after means delete. Keep the store small and local, as
these operations are synchronous. Do not archive source pages or secrets.
