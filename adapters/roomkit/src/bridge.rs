//! The bridge every adapter shares: RoomKit's `Tool` definition, argument
//! decoding, error mapping, call cancellation and the trusted call owner.

use std::future::Future;

use roomkit::model::{Metadata, ToolCall};
use roomkit_ai::{AiTool, ToolError, ToolFuture, ToolResult, current_tool_call};
use roomkit_tools_core::{Definition, Output};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio_util::sync::CancellationToken;

/// The tools whose served calls change what later calls read: the kit's repeat
/// counts start again from them, so a test rerun after an edit is no loop. A
/// shell command may change files too, but marking it would restart the counts
/// at each command, and two commands alternating in a loop would go unnoticed.
const CHANGES_STATE: [&str; 13] = [
    "show_ui",
    "update_ui",
    "dismiss_ui",
    "manage_recipe",
    "manage_checklist",
    "write",
    "edit",
    "patch",
    "move",
    "copy",
    "make_directory",
    "trash",
    "computer_act",
];

/// The native definition as RoomKit declares it: its input schema, unchanged,
/// as the tool's parameters.
pub(crate) fn ai_tool(definition: Definition) -> AiTool {
    let changes_state = CHANGES_STATE.contains(&definition.name.as_str());
    AiTool {
        name: definition.name,
        description: definition.description,
        parameters: definition.input_schema,
        tags: Vec::new(),
        changes_state,
        defer_loading: false,
    }
}

/// Serve the call `name` with `arguments` for the tool named `wire`, as
/// [`serve_result`] does; the model reads the text of `run`'s output, and its
/// data goes to the host, as Python's adapters give them.
pub(crate) fn serve<C, I, T, A, F, Fut>(
    wire: impl AsRef<str> + Send + 'static,
    name: String,
    arguments: Metadata,
    caller: A,
    run: F,
) -> ToolFuture
where
    I: DeserializeOwned,
    T: Serialize,
    A: FnOnce() -> Result<C, ToolError> + Send + 'static,
    C: Send + 'static,
    F: FnOnce(C, I, CancellationToken) -> Fut + Send + 'static,
    Fut: Future<Output = Result<Output<T>, ToolError>> + Send + 'static,
{
    let run = move |caller, input, cancel| {
        let running = run(caller, input, cancel);
        async move { text_for_model(running.await?) }
    };
    serve_result(wire, name, arguments, caller, run)
}

/// The text of `output`, which the model reads again on every later request;
/// its data goes to the host as the current call's structured content,
/// `{"data": ...}`, which the model never reads. Outside a RoomKit tool call
/// nobody reads the data.
pub(crate) fn text_for_model<T: Serialize>(output: Output<T>) -> Result<ToolResult, ToolError> {
    let Output { data, text, .. } = output;
    if let Some(call) = current_tool_call() {
        let data = serde_json::to_value(data).map_err(|error| ToolError::raised(&error))?;
        let copy = Metadata::from_iter([("data".to_owned(), data)]);
        call.structured_content.replace(Some(copy.into()));
    }
    Ok(ToolResult::Text(text))
}

/// Serve the call `name` with `arguments` for the tool named `wire`.
///
/// A call to another tool is not this adapter's to serve, so RoomKit hands it
/// to the next tool. `caller` then names who calls, from RoomKit's current
/// call, or refuses, before the arguments are read, as Python's adapter
/// checks the owner first. Arguments that do not fit the input are refused,
/// as RoomKit refuses them. `run` gets the caller and a token cancelled when
/// RoomKit drops the call, and answers what the model reads.
pub(crate) fn serve_result<C, I, A, F, Fut>(
    wire: impl AsRef<str> + Send + 'static,
    name: String,
    arguments: Metadata,
    caller: A,
    run: F,
) -> ToolFuture
where
    I: DeserializeOwned,
    A: FnOnce() -> Result<C, ToolError> + Send + 'static,
    C: Send + 'static,
    F: FnOnce(C, I, CancellationToken) -> Fut + Send + 'static,
    Fut: Future<Output = Result<ToolResult, ToolError>> + Send + 'static,
{
    Box::pin(async move {
        let wire = wire.as_ref();
        if name != wire {
            return Err(ToolError::unserved(format!(
                "'{wire}' does not serve '{name}'"
            )));
        }
        let caller = caller()?;
        // The call's id plays no part in reading its arguments.
        let input = roomkit_ai::arguments(&ToolCall::new(String::new(), name, arguments))?;
        let cancel = CancellationToken::new();
        let _cancel_on_drop = cancel.clone().drop_guard();
        run(caller, input, cancel).await
    })
}

/// The caller of an adapter any call may use: nobody in particular.
#[expect(
    clippy::unnecessary_wraps,
    reason = "a caller step answers as every other one does"
)]
pub(crate) fn anyone() -> Result<(), ToolError> {
    Ok(())
}

/// The room and the acting agent of the current RoomKit tool call.
///
/// Model arguments never select them. Outside a RoomKit tool call, the
/// `tools` family refuses, as Python's adapter does.
pub(crate) fn current_caller(tools: &str) -> Result<(String, String), ToolError> {
    current_tool_call()
        .and_then(|call| {
            let room = call.room_id?.to_string();
            let agent = call.channel_id?.to_string();
            Some((room, agent))
        })
        .ok_or_else(|| {
            ToolError::refused(format!(
                "{tools} tools require a conversation and an acting agent"
            ))
        })
}

/// The owner key of the current call: see [`roomkit_owner`](crate::roomkit_owner).
pub(crate) fn current_owner(tools: &str) -> Result<String, ToolError> {
    let (room, agent) = current_caller(tools)?;
    Ok(crate::roomkit_owner(&room, &agent))
}

/// A native error as Python's binding and adapters give it to RoomKit, by its
/// variant, in its public words, which leave out OS details and host paths:
/// invalid input and access refusals are refusals, limits and cancellation are
/// failures. The rest raises Python's class: the model reads the class, the
/// observers the class and the words.
pub(crate) fn tool_error(error: &roomkit_tools_core::ToolError) -> ToolError {
    let words = error.to_string();
    match error {
        roomkit_tools_core::ToolError::InvalidInput(_)
        | roomkit_tools_core::ToolError::AccessRefused(_) => ToolError::refused(words),
        roomkit_tools_core::ToolError::LimitExceeded(_)
        | roomkit_tools_core::ToolError::UnsupportedResource(_)
        | roomkit_tools_core::ToolError::Cancelled => ToolError::failed(words),
        roomkit_tools_core::ToolError::Io { .. } => ToolError::raised_as("ToolIOError", words),
        _ => ToolError::raised_as("ToolError", words),
    }
}
