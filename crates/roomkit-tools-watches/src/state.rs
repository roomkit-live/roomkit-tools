use crate::{ManageWatchesInput, Watch, WatchReading, WatchResult, WatchRule};
use jiff::Timestamp;
use roomkit_tools_core::{Output, ToolError};
use roomkit_tools_schedule::Schedule;
use std::time::Duration;

fn invalid(message: &str) -> ToolError {
    ToolError::InvalidInput(message.to_owned())
}

fn line(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= limit && !text.chars().any(char::is_control)
}

fn validate(rule: &WatchRule, backend: &str) -> Result<(), ToolError> {
    if backend == crate::stocks::NAME {
        crate::stocks::listing(&rule.resource, &rule.measure, &rule.reading_unit)?;
        if rule.threshold <= 0.0 {
            return Err(invalid("Use a positive share price"));
        }
    }
    if rule.backend != backend
        || !line(backend, 96)
        || !line(&rule.resource, 2048)
        || !line(&rule.measure, 240)
        || !line(&rule.title, 96)
        || !line(&rule.reading_unit, 96)
        || !matches!(
            rule.comparison.as_str(),
            "changed" | "below" | "above" | "at_most" | "at_least"
        )
        || !rule.threshold.is_finite()
        || !(1..=10080).contains(&rule.every_minutes)
        || !(1..=90).contains(&rule.duration_days)
    {
        return Err(invalid(
            "Invalid watch source, measurement, condition or schedule",
        ));
    }
    Ok(())
}

fn edit(input: &ManageWatchesInput, saved: &WatchRule) -> Result<WatchRule, ToolError> {
    if input.resource.is_some() || input.measure.is_some() || input.reading_unit.is_some() {
        return Err(invalid(
            "Create a new watch for a different source, measure or unit",
        ));
    }
    Ok(WatchRule {
        title: input.title.clone().unwrap_or_else(|| saved.title.clone()),
        comparison: input
            .comparison
            .clone()
            .unwrap_or_else(|| saved.comparison.clone()),
        threshold: input.threshold.unwrap_or(saved.threshold),
        every_minutes: input.every_minutes.unwrap_or(saved.every_minutes),
        duration_days: input.duration_days.unwrap_or(saved.duration_days),
        ..saved.clone()
    })
}

#[doc(hidden)]
pub fn plan_watch(
    backend: &str,
    input: ManageWatchesInput,
    mut watches: Vec<Watch>,
) -> Result<Output<WatchResult>, ToolError> {
    let action = input.action.as_str();
    let changing = matches!(
        action,
        "create" | "update" | "pause" | "resume" | "check_now" | "remove"
    );
    if !changing && !matches!(action, "list" | "status" | "history") {
        return Err(invalid("Unknown watch action"));
    }
    if !matches!(action, "create" | "update")
        && (input.title.is_some()
            || input.resource.is_some()
            || input.measure.is_some()
            || input.reading_unit.is_some()
            || input.comparison.is_some()
            || input.threshold.is_some()
            || input.every_minutes.is_some()
            || input.duration_days.is_some())
    {
        return Err(invalid("Only create and update accept settings"));
    }
    watches.retain(|w| w.proposal.backend == backend);
    if matches!(action, "create" | "list") {
        if input.watch_id.is_some() {
            return Err(invalid("Omit watch_id for create or list"));
        }
    } else {
        watches.retain(|w| Some(&w.watch_id) == input.watch_id.as_ref());
        if watches.len() != 1 {
            return Err(invalid("Use an exact watch_id from list"));
        }
    }
    let proposal = match action {
        "create" => {
            watches.clear();
            Some(WatchRule {
                backend: backend.into(),
                title: input.title.unwrap_or_default(),
                resource: input.resource.unwrap_or_default(),
                measure: input.measure.unwrap_or_default(),
                reading_unit: input.reading_unit.unwrap_or_default(),
                comparison: input.comparison.unwrap_or_default(),
                threshold: input
                    .threshold
                    .ok_or_else(|| invalid("Provide a threshold"))?,
                every_minutes: input.every_minutes.unwrap_or(1440),
                duration_days: input.duration_days.unwrap_or(7),
            })
        }
        "update" => Some(edit(
            &input,
            &watches
                .first()
                .ok_or_else(|| invalid("Missing watch"))?
                .proposal,
        )?),
        _ => None,
    };
    if let Some(rule) = &proposal {
        validate(rule, backend)?;
    }
    for w in &mut watches {
        validate(&w.proposal, backend)?;
        if !line(&w.watch_id, 96) || w.history.len() > 32 {
            return Err(invalid("Invalid stored watch"));
        }
        if matches!(action, "list" | "status") {
            w.history.clear();
        }
    }
    let data = WatchResult {
        action: input.action,
        watches,
        proposal,
        approval_required: changing,
    };
    // Reject impossible changes before asking for approval. Commit rechecks
    // the expiry and uses a conditional write after the user has reviewed it.
    if changing && let Some(current) = data.watches.first() {
        commit_watch(backend, &data, &current.watch_id)?;
    }
    let text = serde_json::to_string(&data).map_err(|_| invalid("Invalid watch data"))?;
    Ok(Output::new(data, text))
}

fn expires(w: &Watch) -> Result<Timestamp, ToolError> {
    let start: Timestamp = w
        .started
        .parse()
        .map_err(|_| invalid("Invalid start time"))?;
    start
        .checked_add(Duration::from_secs(
            u64::from(w.proposal.duration_days) * 86400,
        ))
        .map_err(|_| invalid("Invalid lifetime"))
}

pub(crate) fn clock() -> Timestamp {
    let at = Timestamp::now();
    Timestamp::from_microsecond(at.as_microsecond()).unwrap_or(at)
}

#[doc(hidden)]
pub fn checkable(w: &Watch, backend: &str) -> Result<bool, ToolError> {
    validate(&w.proposal, backend)?;
    if w.state != "active" {
        return Err(invalid("Watch is not active"));
    }
    Ok(clock() < expires(w)?)
}

#[doc(hidden)]
pub fn commit_watch(
    backend: &str,
    change: &WatchResult,
    watch_id: &str,
) -> Result<Option<Watch>, ToolError> {
    if !change.approval_required || !line(watch_id, 96) {
        return Err(invalid("Expected a pending watch change"));
    }
    let at = clock();
    let action = change.action.as_str();
    if action == "create" && change.watches.is_empty() {
        let proposal = change
            .proposal
            .clone()
            .ok_or_else(|| invalid("Missing rule"))?;
        validate(&proposal, backend)?;
        return Ok(Some(Watch {
            watch_id: watch_id.into(),
            proposal,
            state: "active".into(),
            started: at.to_string(),
            due: Some(at.to_string()),
            checked: None,
            value: None,
            problem: String::new(),
            history: Vec::new(),
        }));
    }
    let [before] = change.watches.as_slice() else {
        return Err(invalid("Expected one watch"));
    };
    validate(&before.proposal, backend)?;
    if before.watch_id != watch_id {
        return Err(invalid("Wrong watch ID"));
    }
    let mut next = before.clone();
    match (action, before.state.as_str()) {
        ("remove", _) => return Ok(None),
        ("pause", "active") => {
            next.state = "paused".into();
            next.due = None;
        }
        ("resume", "paused") | ("check_now", "active") => {
            next.state = "active".into();
            next.due = Some(at.to_string());
        }
        ("update", "active" | "paused") => {
            let rule = change
                .proposal
                .as_ref()
                .ok_or_else(|| invalid("Missing updated rule"))?;
            validate(rule, backend)?;
            let old = &before.proposal;
            if old.resource != rule.resource
                || old.measure != rule.measure
                || old.reading_unit != rule.reading_unit
                || at >= expires(before)?
            {
                return Err(invalid("Cannot change source or extend an expired watch"));
            }
            next.proposal = rule.clone();
            if next.state == "active" {
                next.due = Some(at.to_string());
            }
        }
        _ => return Err(invalid("Change is unavailable in this state")),
    }
    if at >= expires(&next)? {
        return Err(invalid("Watch has expired"));
    }
    Ok(Some(next))
}

#[doc(hidden)]
pub fn record_watch(
    backend: &str,
    mut watch: Watch,
    value: Option<f64>,
    failed: bool,
) -> Result<Watch, ToolError> {
    let at = clock();
    let end = expires(&watch)?;
    if !checkable(&watch, backend)? || at >= end {
        watch.state = "expired".into();
        watch.due = None;
        return Ok(watch);
    }
    let rule = &watch.proposal;
    let value = value.filter(|n| n.is_finite() && !failed);
    let matched = value.is_some_and(|n| match rule.comparison.as_str() {
        "below" => n < rule.threshold,
        "above" => n > rule.threshold,
        "at_most" => n <= rule.threshold,
        "at_least" => n >= rule.threshold,
        _ => n.partial_cmp(&rule.threshold) != Some(std::cmp::Ordering::Equal),
    });
    watch.due = if matched {
        watch.state = "matched".into();
        None
    } else {
        let schedule = Schedule::new(
            None,
            Some(u64::from(rule.every_minutes) * 60),
            None,
            None,
            Some(&watch.started),
        )?;
        let next = schedule
            .next_after(&at.to_string())?
            .and_then(|s| s.parse::<Timestamp>().ok())
            .unwrap_or(end);
        Some(next.min(end).to_string())
    };
    let problem = if failed {
        "Check failed"
    } else if value.is_none() && backend == crate::stocks::NAME {
        "No recent session quote"
    } else if value.is_none() {
        "No verified reading"
    } else {
        ""
    };
    watch.value = value;
    watch.problem = problem.into();
    watch.checked = Some(at.to_string());
    watch.history.push(WatchReading {
        checked: at.to_string(),
        value,
        problem: problem.into(),
    });
    watch
        .history
        .drain(..watch.history.len().saturating_sub(32));
    Ok(watch)
}
