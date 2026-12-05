//! Coding-agent declarations for the delegation tools served by the engine.
use roomkit_ai::{AiTool, tasks::DELEGATE_TOOL};
use serde_json::Value;
pub const SHARE_CHANNELS: &str = "share_channels";
const CONTEXT: &str = "context";
const CONTEXT_DESCRIPTION: &str = "Optional. A JSON object, never a string, of what the agent needs besides the task, as named values, for example {\"files\": [\"src/main.rs\"], \"branch\": \"main\"}. It reads it with the task, as data.";
/// The three tools as every agent's requests declare them, which its system
/// prompt lists and its context breakdown counts: the engine serves them to
/// the agent's turns, so they are no tool the agent was built with.
pub fn definitions() -> Vec<AiTool> {
    let engine = |definition: Value| AiTool {
        name: definition["name"].as_str().unwrap_or_default().to_owned(),
        description: definition["description"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        parameters: definition["parameters"].clone(),
        tags: Vec::new(),
        changes_state: false,
        defer_loading: false,
    };
    vec![
        tool(),
        engine(roomkit::tasks::task_status_definition()),
        engine(roomkit::tasks::cancel_task_definition()),
    ]
}

/// The engine's generic tool without `share_channels`, its agents listed in
/// each turn's instruction (`Roster::instruction`).
pub fn tool() -> AiTool {
    let mut tool = DELEGATE_TOOL.clone();
    tool.description = "Hand a task to another agent of this project, which works on it in the \
        background, in a conversation of its own, while you go on. Its result comes back to you \
        in a later message, which you then pass on. Write a complete task: the agent reads none \
        of this conversation, only the task and its context. The agents you can choose are listed \
        in this turn's application instruction."
        .into();
    if let Some(properties) = tool
        .parameters
        .get_mut("properties")
        .and_then(Value::as_object_mut)
    {
        properties.shift_remove(SHARE_CHANNELS);
        if let Some(context) = properties.get_mut(CONTEXT) {
            context["description"] = CONTEXT_DESCRIPTION.into();
        }
    }
    tool
}
