//! Agent-composed A2UI 1.0 surfaces, one per host-selected conversation.
#![forbid(unsafe_code)]

mod a2ui;
mod components;

use std::sync::Arc;

use roomkit_tools_core::{Definition, Output, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use components::Tree;
pub use components::{UiComponent, UiFact, UiIcon, UiTab};

/// A complete layout for an empty surface.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShowUiInput {
    /// List components in display order. A root column is automatic if omitted.
    #[schemars(length(min = 1, max = 64))]
    pub components: Vec<UiComponent>,
}

/// Replace the layout or patch individual components at the current revision.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateUiInput {
    /// Current revision from the last UI result or action.
    pub revision: u64,
    /// Set true for a complete new screen. Omit for a patch by ID.
    #[serde(default)]
    pub replace: bool,
    /// All components in display order for a replacement, or changed nodes for a patch.
    #[schemars(length(min = 1, max = 64))]
    pub components: Vec<UiComponent>,
}

/// Close the current surface.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DismissUiInput {
    /// Current revision from the last UI result or action.
    pub revision: u64,
}

/// Structured content for the host renderer. Deliver messages in list order.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct UiResult {
    /// Increases on each committed change, even across dismissal.
    pub revision: u64,
    /// A2UI 1.0 messages using the Basic catalog.
    pub messages: Vec<Value>,
}

fn invalid(reason: &str) -> ToolError {
    ToolError::InvalidInput(reason.into())
}

#[derive(Default)]
struct State {
    revision: u64,
    tree: Option<Tree>,
    answered: bool,
}

enum Change {
    Show(ShowUiInput),
    Update(UpdateUiInput),
    Dismiss(DismissUiInput),
}

/// One surface for one trusted room, agent and user. Clones share its state.
/// The host delivers the structured output to its renderer in revision order.
#[derive(Clone)]
pub struct UiSession {
    surface_id: Arc<str>,
    state: Arc<Mutex<State>>,
}

impl std::fmt::Debug for UiSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiSession").finish_non_exhaustive()
    }
}

impl UiSession {
    /// Use a fresh, host-generated ID per session, even on reconnect.
    ///
    /// # Errors
    /// The ID must be 1–128 ASCII letters, digits, hyphens or underscores.
    pub fn new(surface_id: &str) -> Result<Self, ToolError> {
        if !components::identifier(surface_id, 128) {
            return Err(invalid("Invalid surface ID"));
        }
        Ok(Self {
            surface_id: surface_id.into(),
            state: Arc::default(),
        })
    }

    /// Contract for creating a surface.
    pub fn show_ui_definition() -> Definition {
        Definition::new::<ShowUiInput, UiResult>(
            "show_ui",
            "Compose a view. List up to 63 components in display order. Omit root for an automatic column. Use unique IDs (1-48 ASCII letters, digits, _ or -). Prefer metrics, tabs and details for structured results. Define each tab child as a separate node. A button sends its ID and only the named input fields as a user reply. Use update_ui on an open view.",
        )
    }

    /// Contract for editing a surface.
    pub fn update_ui_definition() -> Definition {
        Definition::new::<UpdateUiInput, UiResult>(
            "update_ui",
            "Use the current revision. For the next screen set replace=true and list all components in display order as in show_ui. Omit root for an automatic column. For a small edit omit replace and supply only changed nodes by ID, including their parent if adding or removing children. Buttons accept one reply per revision.",
        )
    }

    /// Contract for dismissing a surface.
    pub fn dismiss_ui_definition() -> Definition {
        Definition::new::<DismissUiInput, UiResult>(
            "dismiss_ui",
            "Close the current view at its latest revision when it is no longer needed.",
        )
    }

    /// Build a surface with a validated tree and initial data model.
    ///
    /// # Errors
    /// Rejects cancellation, malformed layouts and a second active view.
    pub async fn show_ui(
        &self,
        input: ShowUiInput,
        cancel: &CancellationToken,
    ) -> Result<Output<UiResult>, ToolError> {
        self.change(Change::Show(input), cancel).await
    }

    /// Atomically replace or patch the view, keeping bindings of surviving fields.
    ///
    /// # Errors
    /// Rejects cancellation, invalid trees, absent views and stale edits.
    pub async fn update_ui(
        &self,
        input: UpdateUiInput,
        cancel: &CancellationToken,
    ) -> Result<Output<UiResult>, ToolError> {
        self.change(Change::Update(input), cancel).await
    }

    /// Delete the surface and invalidate pending replies.
    ///
    /// # Errors
    /// Rejects cancellation, absent views and stale dismissals.
    pub async fn dismiss_ui(
        &self,
        input: DismissUiInput,
        cancel: &CancellationToken,
    ) -> Result<Output<UiResult>, ToolError> {
        self.change(Change::Dismiss(input), cancel).await
    }

    async fn change(
        &self,
        change: Change,
        cancel: &CancellationToken,
    ) -> Result<Output<UiResult>, ToolError> {
        let mut state = self.state.lock().await;
        if cancel.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        let expected = match &change {
            Change::Show(_) => None,
            Change::Update(input) => Some(input.revision),
            Change::Dismiss(input) => Some(input.revision),
        };
        match (expected, &state.tree) {
            (None, Some(_)) => return Err(invalid("View already open. Use update_ui.")),
            (Some(_), None) => return Err(invalid("No view open. Use show_ui.")),
            (Some(n), _) if n != state.revision => {
                return Err(invalid(&format!(
                    "Stale UI revision {n}. Current revision is {}. No changes applied. Retry with the current revision only if the request still applies to this view.",
                    state.revision
                )));
            }
            _ => {}
        }
        let revision = state.revision + 1;
        let tree = match change {
            Change::Show(input) => Some(Tree::build(None, input.components)?),
            Change::Update(input) => {
                let base = if input.replace {
                    None
                } else {
                    state.tree.as_ref()
                };
                Some(Tree::build(base, input.components)?)
            }
            Change::Dismiss(_) => None,
        };
        let messages = a2ui::messages(
            &self.surface_id,
            revision,
            state.tree.as_ref(),
            tree.as_ref(),
        );
        let size = serde_json::to_vec(&messages)
            .map_err(|_| invalid("Malformed UI"))?
            .len();
        if size > 65_536 {
            return Err(ToolError::LimitExceeded("UI messages exceed 64 KiB".into()));
        }
        let status = if tree.is_some() { "open" } else { "closed" };
        if cancel.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        *state = State {
            revision,
            tree,
            answered: false,
        };
        Ok(Output::new(
            UiResult { revision, messages },
            format!("UI {status} (revision {revision})."),
        ))
    }

    /// Validate a renderer action and return only the button ID, revision and
    /// requested field values. Host only. This never invokes another tool.
    ///
    /// # Errors
    /// Refuses malformed, foreign, stale or duplicate actions.
    pub async fn accept_action(&self, message: Value) -> Result<Value, ToolError> {
        let mut state = self.state.lock().await;
        let tree = state.tree.as_ref().ok_or_else(|| invalid("No open view"))?;
        if state.answered {
            return Err(invalid("Already answered at this revision"));
        }
        let answer = a2ui::answer(&self.surface_id, state.revision, tree, message)?;
        state.answered = true;
        Ok(answer)
    }
}
