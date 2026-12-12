# roomkit-tools-schedule

A pull-driven stream of one-time, interval and calendar observations. Each
occurrence carries its intended UTC instant. The host owns the rule identity,
persistence, delivery and any action.

```rust
use roomkit_tools_schedule::{Schedule, ScheduleEventSource};

let weekdays = Schedule::new(None, None, Some("0 8 * * 1-5"), Some("America/Toronto"), None)?;
assert_eq!(
    weekdays.next_after("2026-03-06T13:00:00Z")?.as_deref(),
    Some("2026-03-09T12:00:00Z")
);
let source = ScheduleEventSource::new(weekdays);
# Ok::<(), roomkit_tools_core::ToolError>(())
```

Read the stream on a Tokio runtime with time enabled. Close it or drop it to
release the timer. See the [event source guide](https://github.com/roomkit-live/roomkit-tools/blob/main/guide/event-sources.md#schedules)
for cron syntax, daylight saving time and restart behaviour.
