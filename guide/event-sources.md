# File, desktop, network and schedule event sources

A host can subscribe for the lifetime of an app or a conversation. The Rust
sources implement `futures_core::Stream` and yield typed results. Python
exposes the same sources as async iterators of dictionaries. Each instance
belongs to its consumer. No source stores a history or starts a background
task. The devices that come and go on the local network have
[a source of their own](network.md#changes-on-the-network). Delivery, retention and the choice to interrupt a conversation belong to
the host.

## Folder events

`roomkit_tools_fs::events::FolderEventSource` observes regular files directly
inside a selected directory. Opening it establishes the baseline. Each later
observation contains a relative `name`, its `size_bytes` and a `kind` of
`file_created` or `file_modified`. File contents stay unread. The directory
handle binds sampling to the original directory even if its path is replaced.

```python
from roomkit_tools import FolderEventSource

async def receive_files(folder, handle):
    events = await FolderEventSource.create(folder, wait_for_stable=True)
    try:
        async for event in events:
            await handle(event)
    finally:
        events.close()
```

The source samples once per second by default. `poll_interval_ms` accepts
50 to 60,000 milliseconds. With `wait_for_stable=True`, a changed file must
have the same metadata in a subsequent sample to produce its event. A writer
can resume after a pause. The host decides which names and extensions matter
and what would count as a finished download.

Sampling can miss changes between reads, including a file created and removed
between samples. The source skips subdirectories, links and names that cannot
be represented in UTF-8. A scan over 16,384 directory entries raises a limit
error. A reported name describes a past observation. Applications that later
open it must enforce their own access and identity checks.

## Desktop context on macOS

`roomkit_tools_desktop::events::DesktopContextSource` accepts a host-selected
allowlist of application bundle identifiers. An observation carries only its
`kind`, approved `application` and optional approved `domain`. No screen
capture, window title, clipboard data, key code or typed text enters the event.

```python
from roomkit_tools import DesktopContextSource

async def receive_context(handle):
    events = DesktopContextSource(
        ["com.apple.Terminal", "com.google.Chrome"],
        domains=["google.com", "www.google.com"],
        keyboard_activity=True,
    )
    try:
        async for event in events:
            await handle(event)
    finally:
        events.close()
```

| Event kind | Observation |
| --- | --- |
| `foreground_changed` | An approved application or its front window changed. A null application clears the previous context when the desktop locks or leaves the allowlist. |
| `keyboard_activity` | Keyboard activity was recent while the same approved terminal or browser window and domain remained in front across samples. Continuous activity is coalesced. |
| `domain_changed` | The approved hostname of the foreground browser changed. A null domain clears the previously shared site. |

The source checks at most once per second during ordinary iteration. Sampling
short-lived transitions is best effort. The `keyboard_activity` option enables
the session's keyboard recency signal in Terminal, iTerm2, Ghostty, Alacritty or
kitty. To enable it on approved browser domains, create the source with
`DesktopContextSource.with_browser_keyboard_activity(applications, domains=[...])`.
Secure Event Input clears the observed keyboard context. The first sample
establishes the window and domain. Subsequent samples can report fresh activity
in that same context. The browser's document window identifies it across
suggestion popups. The signal cannot identify which field received input, what
was typed or whether a search was submitted. Typing in the address bar can
count while an approved site is visible. If typing starts on a new tab with
no shared domain, arriving at Google shares its hostname. Earlier typing stays
outside the stream.

Domain sharing is opt-in. In Google Chrome, Chromium, Edge and Brave, the
system helper queries the active tab of a normal window, parses its URL and
returns only an exact HTTP(S) hostname selected by the host. An empty list
skips browser automation. Private windows and denied access yield no domain.
macOS may ask for Automation permission for a browser. A timeout falls back
to application context and delays further domain queries for a minute.

Closing a Python source wakes an outstanding read. Cancelling an in-flight
Python read ends that stream. In Rust, close or drop the stream to release
its resources. On other operating systems the desktop context constructor
returns an unsupported-resource error. Folder observations support Unix and
Windows.

### Try Terminal and Chrome locally

With the package installed, run the example on macOS and switch between the
selected apps. It prints the filtered events to your terminal. Press Control-C
to close it. The example runs without a model or a RoomKit session.

```sh
python ../roomkit-examples/python/desktop/inspection/desktop_context.py com.apple.Terminal com.google.Chrome \
    --domain google.com --domain www.google.com --keyboard-activity --browser-keyboard-activity
```

For iTerm2, use `com.googlecode.iterm2` in place of `com.apple.Terminal`.
Switching from Chrome to a terminal outside the allowlist produces
`foreground_changed` with a null application, clearing the shared Chrome
context. A shared terminal has its bundle ID in `application` and a null
`domain`.

## Schedules

Use `Schedule` to validate a rule and preview an occurrence. Open a fresh
`ScheduleEventSource` for each subscription. A schedule needs no conversation,
model, external service or Python dependency.

```python
from roomkit_tools import Schedule, ScheduleEventSource, reported_events

once = Schedule(once="2027-01-12T14:00:00-05:00")
half_hourly = Schedule(interval_seconds=1800, anchor="2026-01-01T00:00:00Z")
weekdays = Schedule(cron="0 8 * * 1-5", timezone="America/Toronto")
assert weekdays.next_after("2026-03-06T13:00:00Z") == "2026-03-09T12:00:00Z"

provider = reported_events("morning", lambda: ScheduleEventSource(weekdays))
```

A stream yields observations such as
`{"kind":"schedule_due","scheduled_at":"2026-03-09T12:00:00Z"}`.
Pair the intended UTC instant with a stable rule ID when keeping track of
deliveries. The host decides whether to notify someone, save a report in
a room or run a task. It also decides how to handle quiet hours.

- Supply exactly one of `once`, `interval_seconds` or `cron`. Timestamps
  require an explicit UTC offset or `Z`. A one-time stream ends after its
  occurrence. A past one-time stream ends immediately.
- An interval starts one period after its anchor. The default anchor is
  the time the schedule was created. Persist an explicit anchor to keep the
  same cadence across restarts. Intervals count elapsed seconds across clock changes.
- Cron accepts five numeric fields in order, minute, hour, day of month,
  month and weekday. Use `*`, lists, inclusive ranges and steps such as
  `*/15`. Both 0 and 7 mean Sunday. When both day fields are restricted,
  either can match. A day field starting with `*` requires both to match.
  The time zone defaults to UTC. A missing local minute is skipped and a
  repeated minute occurs only at its earlier instant.
- `next_after` is exclusive and returns `None` at the end. Opening arms
  only future occurrences. If the machine sleeps, the armed occurrence can
  arrive late. Subsequent missed ticks are skipped. The timer rechecks wall
  time at least once per minute while polling. Closing releases the timer.

Rust exposes the same types in [roomkit-tools-schedule](../crates/roomkit-tools-schedule/README.md).

## Delivery to a conversation

`reported_events(name, open_events, *, to_message=None)` adapts a stream to
RoomKit's Python source protocol. Pass a factory so each session or
restart opens its own stream. The host supplies `SourceDelivery` when it
attaches the provider. For example, inside an async function with a kit, room
and agent already set up, keep the source attached for the lifetime of the
conversation:

```python
from roomkit.sources import SourceDelivery
from roomkit_tools import DesktopContextSource, reported_events

source = reported_events(
    "computer",
    lambda: DesktopContextSource(
        ["com.apple.Terminal", "com.google.Chrome"],
        domains=["google.com", "www.google.com"],
        keyboard_activity=True,
    ),
)
await kit.attach_source(
    "computer",
    source,
    delivery=SourceDelivery(room_id=room_id, addressed_to=[agent_id], strategy="wait_for_idle"),
)
try:
    await session_finished.wait()  # An asyncio.Event set by the host.
finally:
    await kit.detach_source("computer")
```

The default report carries the native kind, its observation as a JSON body
and in `metadata["observation"]`, and normal priority. A host can supply a
synchronous or asynchronous `to_message(event)` callback. Returning an
`InboundMessage` with an `EventReport` chooses its content, metadata, kind and
priority. Returning `None` drops it before RoomKit sees or stores it. Custom
messages contain only the data the callback chooses to include.

A delivered report becomes part of the room history. A host that only needs
the current situation can consume the underlying stream directly and discard
the last observation when the session ends.

The [runnable RoomKit example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/orchestration/tools/roomkit_event_sources.py) creates a
file in a temporary directory and checks the report received by a mock agent.

### Rust delivery

`roomkit_tools_roomkit::reported_events(name, open_events, to_message)` takes
an async factory that opens a fresh native stream on each start. Pass `None`
for the standard report or an async callback on the typed event. Returning
`Ok(None)` filters it before the room sees it. Enable the adapter's `desktop`
feature to run the desktop example. Folder sources work with its default features.

```rust
use roomkit::model::ChannelId;
use roomkit::sources::{AttachSourceOptions, SourceDelivery, SourceRouting};
use roomkit_tools_fs::events::FolderEventSource;
use roomkit_tools_roomkit::reported_events;

// Inside the host's async session, with an existing kit, room, agent and folder.
let source = reported_events("files", move || {
    FolderEventSource::new(folder.clone(), Some(true), None)
}, None);
let mut delivery = SourceDelivery::new(room);
delivery.addressed_to = Some(vec![agent]);
kit.attach_source(ChannelId::new("files")?, source, AttachSourceOptions {
    delivery: Some(SourceRouting::Fixed(delivery)),
    ..Default::default()
}).await?;
```

For context the agent can read on the next question, address the report to
that agent. Its host-supplied `SpeakPolicy` can return `SpeakMode::Silent`
for these reports and `SpeakMode::Speak` for the question. The separate
`SourceDelivery.silent` option publishes a report to the room's transports
alone.

The [desktop conversation example](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/desktop/desktop_reports.rs)
replays switching from iTerm2 to Chrome, typing on Google and returning to
iTerm2. Its local test model derives the answer from the reports in RoomKit's
actual model request. Run it from the repository root:

```sh
cargo run --manifest-path ../roomkit-examples/rust/tools/Cargo.toml --locked --features desktop --example desktop_reports
```

On macOS, append `-- --live` to try your own session. The example observes
iTerm2, Chrome and the exact domains `google.com` and `www.google.com`. After
a browser keyboard report and a return to iTerm2 it sends the question and
closes the room. Both modes run without credentials.
