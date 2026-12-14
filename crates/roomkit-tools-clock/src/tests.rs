use super::*;
use std::sync::Arc;

#[derive(Debug)]
struct TestClock;

impl ClockBackend for TestClock {
    fn unix_timestamp(&self) -> i64 {
        "2026-01-01T01:30:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second()
    }
    fn timezone(&self) -> Option<String> {
        Some("America/Toronto".into())
    }
}

#[tokio::test]
async fn clocks_share_one_instant_and_report_day_changes() {
    let tool = CurrentTimeTool::new(Arc::new(TestClock));
    let result = tool
        .get_current_time(
            GetCurrentTimeInput {
                timezone: None,
                compare: Some(vec![
                    "Tokyo".into(),
                    "Paris".into(),
                    "Asia/Kathmandu".into(),
                ]),
            },
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    let data = &result.data;
    assert_eq!(data.primary.date, "2025-12-31");
    assert_eq!(data.primary.time, "20:30:00");
    assert_eq!(data.primary.utc_offset, "-05:00");
    assert_eq!(data.compare[0].time, "10:30:00");
    assert_eq!(data.compare[1].day_offset, 1);
    assert_eq!(data.compare[2].utc_offset, "+05:45");
    let reverse = tool
        .get_current_time(
            GetCurrentTimeInput {
                timezone: Some("Tokyo".into()),
                compare: Some(vec!["local".into()]),
            },
            &CancellationToken::new(),
        )
        .await
        .unwrap()
        .data;
    assert_eq!(reverse.primary.day_offset, 0);
    assert_eq!(reverse.compare[0].day_offset, -1);
    assert_eq!(serde_json::to_string(data).unwrap(), result.text);
}

#[tokio::test]
async fn iso_week_year_and_relative_day_use_requested_zone() {
    let tool = DateInfoTool::new(Arc::new(TestClock));
    let cancel = CancellationToken::new();
    let local = tool
        .get_date_info(GetDateInfoInput::default(), &cancel)
        .await
        .unwrap()
        .data;
    assert_eq!(
        (local.week_year, local.week_number, local.quarter),
        (2026, 1, 4)
    );
    assert_eq!(local.day_of_week, "Wednesday");
    let tokyo = tool
        .get_date_info(
            GetDateInfoInput {
                date: Some("tomorrow".into()),
                timezone: Some("Asia/Tokyo".into()),
            },
            &cancel,
        )
        .await
        .unwrap()
        .data;
    assert_eq!(tokyo.date, "2026-01-02");
    let bad = GetDateInfoInput {
        date: Some("2026-02-29".into()),
        timezone: None,
    };
    assert!(tool.get_date_info(bad, &cancel).await.is_err());
}

#[tokio::test]
async fn different_dst_schedules_and_date_line() {
    let tool = ConvertTimeTool::new(Arc::new(TestClock));
    let cancel = CancellationToken::new();
    for (date, expected) in [("2026-03-10", "19:00:00"), ("2026-04-10", "20:00:00")] {
        let mut input = ConvertTimeInput::new("14:00", "Montreal", "Europe/Paris");
        input.date = Some(date.into());
        let result = tool.convert_time(input, &cancel).await.unwrap().data;
        assert_eq!(result.destination.time, expected);
    }
    let input = ConvertTimeInput::new("02:00", "Tokyo", "America/New_York");
    let result = tool.convert_time(input, &cancel).await.unwrap().data;
    assert_eq!(result.source.date, "2026-01-01");
    assert_eq!(result.destination.date, "2025-12-31");
    assert_eq!(result.destination.day_offset, -1);
}

#[tokio::test]
async fn invalid_repeated_or_skipped_times_are_never_shifted() {
    let tool = ConvertTimeTool::new(Arc::new(TestClock));
    for (date, time, expected) in [
        ("2026-03-08", "02:30", "does not exist"),
        ("2026-11-01", "01:30", "occurs twice"),
        ("2026-01-01", "24:00", "HH:MM"),
    ] {
        let mut input = ConvertTimeInput::new(time, "America/Toronto", "Paris");
        input.date = Some(date.into());
        let error = tool
            .convert_time(input, &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }
}

#[tokio::test]
async fn reject_partial_or_cancelled_comparisons() {
    let tool = CurrentTimeTool::new(Arc::new(TestClock));
    let cancel = CancellationToken::new();
    for names in [vec!["Atlantis".into()], vec!["UTC".into(); 4]] {
        let input = GetCurrentTimeInput {
            timezone: None,
            compare: Some(names),
        };
        assert!(matches!(
            tool.get_current_time(input, &cancel).await,
            Err(ToolError::InvalidInput(_))
        ));
    }
    cancel.cancel();
    assert!(matches!(
        tool.get_current_time(GetCurrentTimeInput::default(), &cancel)
            .await,
        Err(ToolError::Cancelled)
    ));
}

#[tokio::test]
async fn overlapping_iana_links_keep_the_requested_city() {
    let tool = CurrentTimeTool::new(Arc::new(TestClock));
    let data = tool
        .get_current_time(
            GetCurrentTimeInput {
                timezone: Some("San Francisco".into()),
                compare: Some(vec!["Buenos Aires".into(), "New York".into()]),
            },
            &CancellationToken::new(),
        )
        .await
        .unwrap()
        .data;
    assert_eq!(data.compare[0].location, "Buenos Aires");
    assert_eq!(data.compare[0].timezone, "America/Argentina/Buenos_Aires");
    assert_eq!(data.compare[1].time, "20:30:00");
}
