use super::*;
use jiff::Timestamp;
use std::time::Duration;

fn skills() -> Skills {
    Skills::from([("briefing".into(), vec!["get_weather".into()])])
}

fn create(schedule: AutomationSchedule) -> ManageAutomationsInput {
    ManageAutomationsInput {
        title: Some("Daily weather".into()),
        schedule: Some(schedule),
        skill: Some("briefing".into()),
        instructions: Some("Summarize the local weather.".into()),
        allowed_tools: Some(vec!["get_weather".into()]),
        ..ManageAutomationsInput::new("create")
    }
}

fn interval() -> AutomationSchedule {
    AutomationSchedule {
        interval_seconds: Some(600),
        ..AutomationSchedule::default()
    }
}

fn saved(schedule: AutomationSchedule) -> Result<Automation, ToolError> {
    let change = AutomationContract::plan(&skills(), create(schedule), vec![])?.data;
    Ok(AutomationContract::commit(&skills(), &change, "one", None)?.unwrap())
}

fn request(action: &str) -> ManageAutomationsInput {
    ManageAutomationsInput {
        automation_id: Some("one".into()),
        ..ManageAutomationsInput::new(action)
    }
}

#[tokio::test]
async fn approval_conflicts_and_revocation() -> Result<(), ToolError> {
    let store = Arc::new(MemoryAutomationStore::new());
    let tool = AutomationTool::new(skills(), Arc::<MemoryAutomationStore>::clone(&store));
    let token = CancellationToken::new();
    let pending = tool
        .manage_automations(create(interval()), &token)
        .await?
        .data;
    assert!(pending.approval_required && store.entries()?.is_empty());
    let saved = tool.commit(&pending, "one")?.unwrap();
    assert!(tool.commit(&pending, "one").is_err());
    assert!(tool.claim(&saved)?.is_none());
    let pause = tool
        .manage_automations(request("pause"), &token)
        .await?
        .data;
    let now = tool
        .manage_automations(request("run_now"), &token)
        .await?
        .data;
    assert!(tool.claim(&saved)?.is_none());
    let revoked = AutomationTool::new(Skills::new(), Arc::<MemoryAutomationStore>::clone(&store));
    assert!(matches!(
        revoked.commit(&now, "one"),
        Err(ToolError::AccessRefused(_))
    ));
    let queued = tool.commit(&now, "one")?.unwrap();
    assert!(matches!(
        revoked.claim(&queued),
        Err(ToolError::AccessRefused(_))
    ));
    assert!(tool.commit(&pause, "one").is_err());
    let running = tool.claim(&queued)?.unwrap();
    assert!(tool.claim(&queued)?.is_none());
    assert!(tool.claim(&running)?.is_none());
    assert!(
        tool.manage_automations(request("remove"), &token)
            .await
            .is_err()
    );
    let finished = revoked.finish(&running, false, "Interrupted")?.unwrap();
    assert_eq!(finished.next_run, saved.next_run);
    assert!(tool.finish(&running, true, "Duplicate")?.is_none());
    let log = tool
        .manage_automations(request("history"), &token)
        .await?
        .data;
    assert!(!log.approval_required && log.automations[0].history.len() == 1);
    assert!(tool.commit(&log, "one").is_err());
    let pause = revoked
        .manage_automations(request("pause"), &token)
        .await?
        .data;
    let paused = revoked.commit(&pause, "one")?.unwrap();
    assert!(paused.next_run.is_none());
    assert_eq!(paused.history, finished.history);
    let remove = revoked
        .manage_automations(request("remove"), &token)
        .await?
        .data;
    assert!(revoked.commit(&remove, "one")?.is_none());
    assert_eq!(store.entries()?, Vec::<Automation>::new());
    token.cancel();
    assert!(matches!(
        tool.manage_automations(create(interval()), &token).await,
        Err(ToolError::Cancelled)
    ));
    Ok(())
}

#[test]
fn recurring_coalesces_missed_ticks_and_caps_history() -> Result<(), ToolError> {
    let mut item = saved(interval())?;
    let anchor = item.anchor.parse::<Timestamp>().unwrap();
    for n in 0..34 {
        let now = anchor + Duration::from_secs(1800 + n * 600);
        let running = AutomationContract::claim_at(&skills(), &item, now)?.unwrap();
        item = AutomationContract::finish_at(
            &running,
            true,
            &format!("Run {n}"),
            now + Duration::from_secs(2),
        )?;
        assert_eq!(
            item.next_run,
            Some((now + Duration::from_secs(600)).to_string())
        );
        assert!(AutomationContract::claim_at(&skills(), &item, now)?.is_none());
    }
    assert_eq!(item.history.len(), 32);
    assert_eq!(item.history[0].summary, "Run 2");
    Ok(())
}

#[test]
fn one_time_stops_after_execution() -> Result<(), ToolError> {
    let once = "2099-04-05T12:30:00Z";
    let item = saved(AutomationSchedule {
        once: Some(once.into()),
        ..AutomationSchedule::default()
    })?;
    let due = once.parse::<Timestamp>().unwrap();
    assert!(
        AutomationContract::claim_at(&skills(), &item, due - Duration::from_secs(1))?.is_none()
    );
    let running = AutomationContract::claim_at(&skills(), &item, due)?.unwrap();
    let done = AutomationContract::finish_at(&running, true, "Ready", due)?;
    assert_eq!(done.state, "completed");
    assert!(done.next_run.is_none());
    assert!(AutomationContract::claim_at(&skills(), &done, due)?.is_none());
    Ok(())
}

#[test]
fn calendar_stays_at_local_time_across_spring_change() -> Result<(), ToolError> {
    let mut item = saved(AutomationSchedule {
        cron: Some("0 7 * * 1-5".into()),
        timezone: Some("America/Toronto".into()),
        ..AutomationSchedule::default()
    })?;
    let friday = "2026-03-06T12:00:00Z";
    item.next_run = Some(friday.into());
    let due = friday.parse::<Timestamp>().unwrap();
    let running = AutomationContract::claim_at(&skills(), &item, due)?.unwrap();
    let next = AutomationContract::finish_at(&running, true, "Ready", due)?;
    assert_eq!(next.next_run.as_deref(), Some("2026-03-09T11:00:00Z"));
    Ok(())
}
