use futures_util::StreamExt;
use serde_json::json;

use super::*;

fn calendar(expression: &str, zone: &str) -> Schedule {
    Schedule::new(None, None, Some(expression), Some(zone), None).unwrap()
}

fn check(rule: &Schedule, after: &str, next: &str) {
    assert_eq!(rule.next_after(after).unwrap().as_deref(), Some(next));
}

#[test]
fn once_is_absolute_and_exclusive() {
    let rule = Schedule::new(Some("2026-12-15T14:00:00-05:00"), None, None, None, None).unwrap();
    check(&rule, "2026-12-15T18:59:59.999Z", "2026-12-15T19:00:00Z");
    assert_eq!(rule.next_after("2026-12-15T19:00:00Z").unwrap(), None);
    assert!(rule.next_after("2026-12-15T19:00:00").is_err());
}

#[test]
fn intervals_keep_phase_across_dst_and_before_the_first_tick() {
    let rule = Schedule::new(
        None,
        Some(1800),
        None,
        None,
        Some("2026-03-08T01:45:00.5-05:00"),
    )
    .unwrap();
    check(&rule, "2026-03-07T12:00:00Z", "2026-03-08T07:15:00.5Z");
    check(
        &rule,
        "2026-03-08T03:15:00.5-04:00",
        "2026-03-08T07:45:00.5Z",
    );
    check(&rule, "2026-05-09T00:08:09Z", "2026-05-09T00:15:00.5Z");
}

#[test]
fn calendar_skips_gaps_and_uses_only_the_first_fold() {
    let rule = calendar("30 2 * * *", "America/Toronto");
    check(&rule, "2026-03-07T07:30:00Z", "2026-03-09T06:30:00Z");
    let rule = calendar("30 1 * * *", "America/Toronto");
    check(&rule, "2026-11-01T05:00:00Z", "2026-11-01T05:30:00Z");
    check(&rule, "2026-11-01T05:30:00Z", "2026-11-02T06:30:00Z");
    check(&rule, "2026-11-01T06:00:00Z", "2026-11-02T06:30:00Z");
}

#[test]
fn calendar_supports_ranges_lists_steps_and_leap_days() {
    let rule = calendar("*/15 8,10-12 * * 1-5", "America/Toronto");
    check(&rule, "2026-03-06T17:45:00Z", "2026-03-09T12:00:00Z");
    check(&rule, "2026-03-09T12:00:00Z", "2026-03-09T12:15:00Z");
    check(&rule, "2026-03-09T12:45:20Z", "2026-03-09T14:00:00Z");
    check(
        &calendar("0 0 29 2 *", "UTC"),
        "2096-02-29T00:00:00Z",
        "2104-02-29T00:00:00Z",
    );
}

#[test]
fn restricted_days_match_either_and_sunday_has_two_spellings() {
    for expression in ["0 0 2 * 0", "0 0 2 * 7"] {
        let rule = calendar(expression, "UTC");
        check(&rule, "2026-02-01T00:00:00Z", "2026-02-02T00:00:00Z");
        check(&rule, "2026-02-02T00:00:00Z", "2026-02-08T00:00:00Z");
    }
}

#[test]
fn rejects_invalid_and_ambiguous_settings() {
    for expression in [
        "0 0 31 2 *",
        "0 24 * * *",
        "60 * * * *",
        "* * * *",
        "*/0 * * * *",
        "* * * * 7-2",
        "* * * * 8",
        "5, * * * *",
        "0 0 * * * *",
        "0 0 0 * *",
    ] {
        assert!(
            Schedule::new(None, None, Some(expression), None, None).is_err(),
            "{expression}"
        );
    }
    assert!(Schedule::new(None, None, None, None, None).is_err());
    assert!(Schedule::new(None, Some(0), None, None, None).is_err());
    assert!(Schedule::new(None, Some(u64::MAX), None, None, None).is_err());
    assert!(Schedule::new(None, Some(1), None, Some("UTC"), None).is_err());
    assert!(Schedule::new(Some("2026-01-01T00:00:00Z"), Some(1), None, None, None).is_err());
    assert!(Schedule::new(None, None, Some("* * * * *"), Some("Unknown/City"), None).is_err());
}

#[test]
fn a_late_tick_keeps_its_timestamp_and_skips_the_backlog() {
    let anchor = "2026-01-01T00:00:00Z";
    let rule = Schedule::new(None, Some(10), None, None, Some(anchor)).unwrap();
    let mut source = ScheduleEventSource {
        due: rule.next(timestamp(anchor).unwrap()),
        schedule: rule,
        timer: None,
    };
    let late = timestamp("2026-01-01T00:01:47Z").unwrap();
    let event = source.take_due(late).unwrap();
    assert_eq!(
        serde_json::to_value(event).unwrap(),
        json!({
            "kind": "schedule_due", "scheduled_at": "2026-01-01T00:00:10Z"
        })
    );
    assert!(source.take_due(late).is_none());
    assert_eq!(source.due, Some(timestamp("2026-01-01T00:01:50Z").unwrap()));
}

#[tokio::test]
async fn past_and_closed_sources_end_without_waiting() {
    let past = Schedule::new(Some("2000-01-01T00:00:00Z"), None, None, None, None).unwrap();
    assert!(ScheduleEventSource::new(past).next().await.is_none());
    let mut stream = ScheduleEventSource::new(calendar("* * * * *", "UTC"));
    stream.close();
    assert!(stream.next().await.is_none());
}
