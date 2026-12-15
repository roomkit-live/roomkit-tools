use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A model can inspect records and request changes. Only the host can commit or sample.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManageWatchesInput {
    /// list, status, history, create, update, pause, resume, `check_now` or remove.
    pub action: String,
    /// Exact ID from list for an existing watch.
    pub watch_id: Option<String>,
    /// Short label, required for create.
    pub title: Option<String>,
    /// Source identifier such as a public URL or city. Only for create.
    pub resource: Option<String>,
    /// Exact quantity and variant, only for create.
    pub measure: Option<String>,
    /// Exact unit, only for create. No conversion.
    pub reading_unit: Option<String>,
    /// changed, below, `at_most`, above or `at_least`.
    pub comparison: Option<String>,
    /// Reference value for changed or target for a limit.
    pub threshold: Option<f64>,
    /// Check interval in minutes (1 to 10080, default 1440).
    pub every_minutes: Option<u32>,
    /// Lifetime from original approval in days (1 to 90, default 7).
    pub duration_days: Option<u32>,
}

impl ManageWatchesInput {
    /// Begin an operation with no optional fields.
    pub fn new(action: &str) -> Self {
        Self {
            action: action.into(),
            watch_id: None,
            title: None,
            resource: None,
            measure: None,
            reading_unit: None,
            comparison: None,
            threshold: None,
            every_minutes: None,
            duration_days: None,
        }
    }
}

/// The rule reviewed by the user. Source and measurement are immutable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WatchRule {
    /// Host-selected provider.
    pub backend: String,
    /// Display name.
    pub title: String,
    /// Public identifier interpreted by this provider.
    pub resource: String,
    /// Quantity to sample.
    pub measure: String,
    /// Required unit.
    pub reading_unit: String,
    /// Numeric condition.
    pub comparison: String,
    /// Target or baseline, never an observation.
    pub threshold: f64,
    /// Fixed interval, anchored at approval.
    pub every_minutes: u32,
    /// Lifetime including time spent paused.
    pub duration_days: u32,
}

/// One completed attempt. No source content is retained.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WatchReading {
    /// UTC timestamp.
    pub checked: String,
    /// None means unknown, never zero.
    pub value: Option<f64>,
    /// Empty on success.
    pub problem: String,
}

/// Host snapshot, shared across conversations in one private scope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    /// Opaque host key, stable across edits.
    pub watch_id: String,
    /// Approved parameters.
    pub proposal: WatchRule,
    /// active, paused, expired or matched.
    pub state: String,
    /// Original approval time in UTC.
    pub started: String,
    /// Next wake-up (may be the expiry boundary).
    pub due: Option<String>,
    /// Last attempt, if any.
    pub checked: Option<String>,
    /// Latest attempt's verified reading.
    pub value: Option<f64>,
    /// Last problem or pause reason.
    pub problem: String,
    /// Latest 32 attempts in time order. Omitted from list and status summaries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<WatchReading>,
}

/// A read or a pending request. Calling the tool never changes a record.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WatchResult {
    /// Requested operation.
    pub action: String,
    /// Saved records, before any requested change.
    pub watches: Vec<Watch>,
    /// Candidate settings for create or update.
    pub proposal: Option<WatchRule>,
    /// A request with this flag has not been executed.
    pub approval_required: bool,
}
