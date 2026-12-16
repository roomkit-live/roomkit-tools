use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One of an absolute instant, a fixed interval or a calendar rule with a zone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutomationSchedule {
    /// Future timestamp with Z or a UTC offset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub once: Option<String>,
    /// Seconds between occurrences, at least 60. Anchored when approved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval_seconds: Option<u64>,
    /// Numeric five-field expression, e.g. 0 7 * * 1-5 for weekday mornings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    /// IANA name, required with cron, e.g. America/Toronto.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
}

/// The complete model-facing input. No approvals or execution controls.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManageAutomationsInput {
    /// list, status, history, create, update, pause, resume, `run_now` or remove.
    pub action: String,
    /// Exact ID from list. Omit for create and list.
    pub automation_id: Option<String>,
    /// Short label for the user.
    pub title: Option<String>,
    /// When to run. An update replaces this entire field.
    pub schedule: Option<AutomationSchedule>,
    /// Name of one enabled skill.
    pub skill: Option<String>,
    /// Task for that skill.
    pub instructions: Option<String>,
    /// Requested subset of the skill's permitted tools. Defaults to none on create.
    pub allowed_tools: Option<Vec<String>>,
}

impl ManageAutomationsInput {
    /// Start with no optional fields.
    pub fn new(action: &str) -> Self {
        Self {
            action: action.into(),
            automation_id: None,
            title: None,
            schedule: None,
            skill: None,
            instructions: None,
            allowed_tools: None,
        }
    }
}

/// The exact settings to display to the user before approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutomationRule {
    /// Label for the user.
    pub title: String,
    /// Trigger in local calendar time or elapsed time.
    pub schedule: AutomationSchedule,
    /// Skill selected from the host catalogue.
    pub skill: String,
    /// User-reviewed task instructions.
    pub instructions: String,
    /// Maximum access for this task, always subject to current host policy.
    pub allowed_tools: Vec<String>,
}

/// A concise host report, never instructions for the next run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutomationRun {
    /// UTC claim time.
    pub started: String,
    /// UTC completion time.
    pub finished: String,
    /// Whether the host reported success.
    pub success: bool,
    /// Short host-supplied description of the result or failure.
    pub summary: String,
}

/// Private store snapshot. Every transition compares against the preceding snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Automation {
    /// Stable host-assigned key.
    pub automation_id: String,
    /// Increases on every change including a claim or completion.
    pub revision: u64,
    /// Approved task and maximum access.
    pub proposal: AutomationRule,
    /// active, paused, running or completed.
    pub state: String,
    /// UTC approval time for the current schedule.
    pub anchor: String,
    /// Scheduled UTC occurrence. An approved manual request may be due earlier.
    pub next_run: Option<String>,
    /// An approved, unclaimed immediate run.
    pub run_requested: bool,
    /// UTC claim time while running.
    pub started: Option<String>,
    /// Last 32 summaries in chronological order, included on history.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<AutomationRun>,
}

/// Model-visible response. A request for approval has no effect on its own.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutomationResult {
    /// Requested action.
    pub action: String,
    /// Existing records before any proposed change.
    pub automations: Vec<Automation>,
    /// Full candidate for create or update.
    pub proposal: Option<AutomationRule>,
    /// Only the host may approve a change.
    pub approval_required: bool,
    /// How to present a pending change while the host waits for a decision.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instruction: Option<String>,
}
