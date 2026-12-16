use crate::{
    Automation, AutomationContract, AutomationResult, AutomationRule, AutomationRun, Skills,
    invalid, stale,
};
use jiff::Timestamp;
use roomkit_tools_core::ToolError;
use roomkit_tools_schedule::Schedule;

fn line(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.chars().count() <= max && !value.chars().any(char::is_control)
}

fn text(value: &str, max: usize) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= max
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

impl AutomationRule {
    fn authorize(&self, skills: &Skills) -> Result<(), ToolError> {
        if !line(&self.title, 96) || !line(&self.skill, 128) || !text(&self.instructions, 4096) {
            return Err(invalid(
                "Provide a title, an enabled skill and task instructions",
            ));
        }
        let permitted = skills
            .get(&self.skill)
            .ok_or_else(|| ToolError::AccessRefused("Skill unavailable".into()))?;
        if self.allowed_tools.len() > 32 {
            return Err(invalid("Request at most 32 tools"));
        }
        let mut seen = std::collections::BTreeSet::new();
        for tool in &self.allowed_tools {
            if !line(tool, 128) || !seen.insert(tool) {
                return Err(invalid("Use unique tool names"));
            }
            if tool == "manage_automations" || !permitted.contains(tool) {
                return Err(ToolError::AccessRefused(
                    "Tool unavailable for this skill".into(),
                ));
            }
        }
        Ok(())
    }

    fn next(&self, anchor: &str, now: &str) -> Result<Option<String>, ToolError> {
        let s = &self.schedule;
        if s.cron.is_some() != s.timezone.is_some()
            || s.interval_seconds.is_some_and(|n| n < 60)
            || s.cron.as_ref().is_some_and(|v| !line(v, 256))
            || s.timezone.as_ref().is_some_and(|v| !line(v, 96))
            || s.once.as_ref().is_some_and(|v| !line(v, 96))
        {
            return Err(invalid(
                "Use once with an offset, interval_seconds >= 60, or cron with timezone",
            ));
        }
        Schedule::new(
            s.once.as_deref(),
            s.interval_seconds,
            s.cron.as_deref(),
            s.timezone.as_deref(),
            s.interval_seconds.map(|_| anchor),
        )?
        .next_after(now)
    }
}

impl Automation {
    fn advance(&mut self) -> Result<(), ToolError> {
        self.revision = self.revision.checked_add(1).ok_or_else(stale)?;
        Ok(())
    }

    fn schedule(&mut self, now: &str) -> Result<(), ToolError> {
        let due = self
            .proposal
            .next(&self.anchor, now)?
            .ok_or_else(|| invalid("Schedule has no future occurrence"))?;
        self.next_run = (self.state == "active").then_some(due);
        Ok(())
    }
}

impl AutomationContract {
    /// # Errors
    /// Reject stale, invalid or unauthorized changes.
    pub fn commit(
        skills: &Skills,
        change: &AutomationResult,
        id: &str,
        before: Option<&Automation>,
    ) -> Result<Option<Automation>, ToolError> {
        let action = change.action.as_str();
        if !change.approval_required
            || !line(id, 96)
            || matches!(action, "create" | "update") != change.proposal.is_some()
        {
            return Err(invalid("Expected a pending automation change"));
        }
        let now = Timestamp::now().to_string();
        if action == "create" && change.automations.is_empty() && before.is_none() {
            let proposal = change.proposal.clone().ok_or_else(stale)?;
            proposal.authorize(skills)?;
            let mut next = Automation {
                automation_id: id.into(),
                revision: 1,
                proposal,
                state: "active".into(),
                anchor: now.clone(),
                next_run: None,
                run_requested: false,
                started: None,
                history: vec![],
            };
            next.schedule(&now)?;
            return Ok(Some(next));
        }
        let mut next = before.ok_or_else(stale)?.clone();
        let history = std::mem::take(&mut next.history);
        if next.automation_id != id || change.automations.as_slice() != std::slice::from_ref(&next)
        {
            return Err(stale());
        }
        next.history = history;
        match (action, next.state.as_str()) {
            ("remove", "active" | "paused" | "completed") => return Ok(None),
            ("pause", "active") => {
                next.state = "paused".into();
                next.run_requested = false;
                next.next_run = None;
            }
            ("resume", "paused") => {
                next.proposal.authorize(skills)?;
                next.state = "active".into();
                next.schedule(&now)?;
            }
            ("update", "active" | "paused") if !next.run_requested => {
                let rule = change.proposal.as_ref().ok_or_else(stale)?;
                rule.authorize(skills)?;
                let reschedule = next.proposal.schedule != rule.schedule;
                next.proposal = rule.clone();
                if reschedule {
                    next.anchor.clone_from(&now);
                    next.schedule(&now)?;
                }
            }
            ("run_now", "active") if !next.run_requested => {
                next.proposal.authorize(skills)?;
                next.run_requested = true;
            }
            _ => {
                return Err(invalid(
                    "Action unavailable in the current automation state",
                ));
            }
        }
        next.advance()?;
        Ok(Some(next))
    }

    /// # Errors
    /// Reject revoked permissions or invalid schedules.
    pub fn claim(skills: &Skills, current: &Automation) -> Result<Option<Automation>, ToolError> {
        Self::claim_at(skills, current, Timestamp::now())
    }

    pub(crate) fn claim_at(
        skills: &Skills,
        current: &Automation,
        now: Timestamp,
    ) -> Result<Option<Automation>, ToolError> {
        if current.state != "active" {
            return Ok(None);
        }
        let due = current
            .next_run
            .as_deref()
            .and_then(|at| at.parse::<Timestamp>().ok())
            .ok_or_else(|| invalid("Missing next run"))?;
        if !current.run_requested && due > now {
            return Ok(None);
        }
        current.proposal.authorize(skills)?;
        let mut running = current.clone();
        running.state = "running".into();
        running.started = Some(now.to_string());
        running.run_requested = false;
        running.advance()?;
        Ok(Some(running))
    }

    /// # Errors
    /// Reject invalid completion data or schedules.
    pub fn finish(
        running: &Automation,
        success: bool,
        summary: &str,
    ) -> Result<Automation, ToolError> {
        Self::finish_at(running, success, summary, Timestamp::now())
    }

    pub(crate) fn finish_at(
        running: &Automation,
        success: bool,
        summary: &str,
        now: Timestamp,
    ) -> Result<Automation, ToolError> {
        if running.state != "running" || !text(summary, 1024) {
            return Err(invalid(
                "Expected a running task and a result of 1 to 1024 characters",
            ));
        }
        let mut next = running.clone();
        let started = next.started.take().ok_or_else(stale)?;
        let finished = now.to_string();
        // Resuming the original grid skips missed ticks, including while the task ran.
        next.next_run = next.proposal.next(&next.anchor, &finished)?;
        next.state = if next.next_run.is_some() {
            "active"
        } else {
            "completed"
        }
        .into();
        next.history.push(AutomationRun {
            started,
            finished,
            success,
            summary: summary.into(),
        });
        next.history.drain(..next.history.len().saturating_sub(32));
        next.advance()?;
        Ok(next)
    }
}
