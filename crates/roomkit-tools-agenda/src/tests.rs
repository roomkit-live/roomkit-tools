use super::*;
use std::sync::Arc;

const DAY: &str = "2026-03-08";

#[derive(Debug)]
struct Calendar;

fn event(start: &str, end: &str) -> CalendarEvent {
    CalendarEvent {
        title: "  Weekly\n meeting  ".into(),
        start: start.into(),
        end: end.into(),
        location: Some("  ".into()),
    }
}

impl CalendarBackend for Calendar {
    fn name(&self) -> &'static str {
        "test-calendar"
    }

    fn events<'a>(
        &'a self,
        date: &'a str,
        _: &'a CancellationToken,
    ) -> AgendaFuture<'a, Vec<CalendarEvent>> {
        Box::pin(async move {
            assert_eq!(date, DAY);
            Ok(vec![
                event("2026-03-08T09:00", "2026-03-08T10:00"),
                event("2026-03-07", DAY),
                event("2026-03-07T23:30", "2026-03-08T00:15"),
                event("2026-03-09", "2026-03-10"),
                event(DAY, "2026-03-09"),
            ])
        })
    }
}

#[derive(Debug)]
struct Reminders;

impl ReminderBackend for Reminders {
    fn name(&self) -> &'static str {
        "test-reminders"
    }
    fn reminders<'a>(
        &'a self,
        _: Option<&'a str>,
        _: &'a CancellationToken,
    ) -> AgendaFuture<'a, Vec<ReminderItem>> {
        Box::pin(async {
            Ok([
                None,
                Some("2026-03-09"),
                Some("2026-03-08T15:20"),
                Some(DAY),
            ]
            .into_iter()
            .map(|due| ReminderItem {
                title: "Call".into(),
                due: due.map(str::to_owned),
            })
            .collect())
        })
    }
}

#[tokio::test]
async fn events_overlap_one_local_day() {
    let input = GetAgendaInput {
        date: Some(DAY.into()),
    };
    let output = AgendaTool::new(Arc::new(Calendar))
        .get_agenda(input, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(output.data.provider, "test-calendar");
    assert_eq!(output.data.events.len(), 3);
    assert_eq!(output.data.events[0].start, "2026-03-07T23:30");
    assert_eq!(output.data.events[1].start, DAY);
    assert_eq!(output.data.events[2].title, "Weekly meeting");
    assert!(output.data.events[2].location.is_none());
    assert_eq!(serde_json::to_string(&output.data).unwrap(), output.text);
}

#[tokio::test]
async fn undated_reminders_only_appear_in_unfiltered_results() {
    let tool = RemindersTool::new(Arc::new(Reminders));
    let cancel = CancellationToken::new();
    let all = tool
        .get_reminders(GetRemindersInput::default(), &cancel)
        .await
        .unwrap()
        .data;
    assert_eq!(all.provider, "test-reminders");
    assert_eq!(all.reminders.len(), 4);
    assert!(all.reminders[3].due.is_none());
    let day = tool
        .get_reminders(
            GetRemindersInput {
                date: Some(DAY.into()),
            },
            &cancel,
        )
        .await
        .unwrap()
        .data;
    assert_eq!(day.reminders.len(), 2);
    assert_eq!(day.reminders[0].due.as_deref(), Some(DAY));
}

#[test]
fn rejects_invalid_dates_or_ranges_and_bounds_results() {
    for text in ["2026-02-29", "2026-3-8", "all", "2026-03-08T00:00"] {
        assert!(resolve_day(Some(text), false).is_err());
    }
    assert!(
        render_agenda(
            "calendar",
            DAY.into(),
            vec![event("2026-03-08T12:00", "2026-03-08T09:00")]
        )
        .is_err()
    );
    let items = vec![event(DAY, "2026-03-09"); 19];
    let result = render_agenda("calendar", DAY.into(), items).unwrap().data;
    assert!(result.truncated);
    assert_eq!(result.events.len(), 18);
    assert!(
        render_agenda("calendar", DAY.into(), vec![])
            .unwrap()
            .data
            .events
            .is_empty()
    );
}

#[tokio::test]
async fn cancelled_before_polling() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let tool = AgendaTool::new(Arc::new(Calendar));
    let result = tool.get_agenda(GetAgendaInput::default(), &cancel).await;
    assert!(matches!(result, Err(ToolError::Cancelled)));
}
