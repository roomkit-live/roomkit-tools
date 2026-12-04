mod capture;
mod grid;
use capture::PixelSize;

use std::{
    fmt::Write as _,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, CallToolResult, ClientConfig, ContentBlock, ProtocolVersion},
};
use roomkit_tools_core::{Output, ToolError};
use roomkit_tools_image::{ImageMime, ImagePayload};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::{
    ComputerActInput, ComputerActResult, ComputerBackend, ComputerFuture,
    ComputerInspectWindowInput, ComputerInspectWindowResult, ComputerListWindowsInput,
    ComputerListWindowsResult, ComputerObservation, ComputerWindow,
};

const MAX_TEXT: usize = 100_000;
const MAX_WINDOWS: usize = 256;
const MAX_IMAGE: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
struct Listed {
    windows: Vec<DriverWindow>,
}
#[derive(Deserialize)]
struct DriverWindow {
    pid: u64,
    window_id: u64,
    app_name: Option<String>,
    title: String,
}
#[derive(Deserialize)]
struct State {
    pid: u64,
    window_id: u64,
    tree_markdown: String,
    #[serde(default)]
    window_bounds: Value,
    #[serde(default)]
    degraded: bool,
    elements_complete: Option<bool>,
    #[serde(default)]
    truncated: bool,
}

/// Host-owned command and argument vector for Cua Driver over stdio.
/// Each observation opens a short-lived MCP session on that desktop.
#[derive(Clone)]
pub struct CuaDriver {
    program: String,
    args: Vec<String>,
}

impl std::fmt::Debug for CuaDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CuaDriver").finish_non_exhaustive()
    }
}

impl CuaDriver {
    /// Find the installed local driver on PATH or in the user's Cua install directory.
    /// Pin the executable found so a GUI launch can use it even with a limited PATH.
    #[must_use]
    pub fn detect_local() -> Option<Self> {
        let path = installed("cua-driver")?;
        Some(Self::new(path.to_str()?.to_owned(), vec!["mcp".into()]))
    }

    /// Connect to a Linux Cua desktop Space with Cua Driver installed inside.
    /// The Cua CLI transports MCP over stdin/stdout as an argument vector.
    ///
    /// # Errors
    /// Returns invalid input for an empty or malformed Space reference.
    pub fn for_space(space: &str) -> Result<Self, ToolError> {
        if space.is_empty()
            || space.len() > 160
            || space.starts_with('-')
            || !space
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._:-/".contains(&c))
        {
            return Err(ToolError::InvalidInput(
                "Enter a Cua Space name or reference, for example local:ubuntu".into(),
            ));
        }
        let launcher = installed("cua")
            .and_then(|p| p.into_os_string().into_string().ok())
            .unwrap_or_else(|| "cua".into());
        let args = [
            "sb",
            "exec",
            "-i",
            space,
            "--",
            "/opt/cua/desktop/desktop-env.sh",
            "cua-driver",
            "mcp",
            "--direct",
        ];
        Ok(Self::new(launcher, args.map(str::to_owned).into()))
    }

    /// Configure a local driver or a wrapper that starts it on a particular desktop.
    /// For a local installation use program `cua-driver` and arguments `["mcp"]`.
    pub fn new(program: String, args: Vec<String>) -> Self {
        Self { program, args }
    }

    async fn call(
        &self,
        name: &'static str,
        mut arguments: Map<String, Value>,
        after: Option<Map<String, Value>>,
        cancel: &CancellationToken,
    ) -> Result<DriverReply, ToolError> {
        let run = async {
            let mut command = Command::new(&self.program);
            command
                .args(&self.args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let mut child = command.spawn().map_err(|source| ToolError::Io {
                operation: "start Cua Driver",
                source,
            })?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| invalid("missing driver stdout"))?;
            let stdin = child
                .stdin
                .take()
                .ok_or_else(|| invalid("missing driver stdin"))?;
            let mut config = ClientConfig::default();
            config.protocol_version = ProtocolVersion::V_2025_06_18;
            let client = config
                .serve((stdout, stdin))
                .await
                .map_err(|e| failure("connect to Cua Driver", e))?;
            if matches!(name, "click" | "drag") {
                prepare_pointer(&client, name, &mut arguments).await?;
            }
            let response = client
                .call_tool(CallToolRequestParams::new(name).with_arguments(arguments))
                .await
                .map_err(|e| failure("call Cua Driver", e))?;
            // Dispatch may already have taken effect when the peer closes.
            let response = checked(response)?;
            Ok((child, client, response))
        };
        // Once the action has a receipt, a failed follow-up read must never discard it.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let operation = async {
            let (_child, client, response) = tokio::time::timeout_at(deadline, run)
                .await
                .map_err(|_| deadline_error())??;
            let observed = if let Some(query) = after {
                let read = client.call_tool(
                    CallToolRequestParams::new("get_window_state").with_arguments(query),
                );
                Some(match tokio::time::timeout_at(deadline, read).await {
                    Ok(reply) => reply
                        .map_err(|e| failure("read window after input", e))
                        .and_then(checked),
                    Err(_) => Err(deadline_error()),
                })
            } else {
                None
            };
            let closed = tokio::time::timeout_at(deadline, client.cancel()).await;
            if matches!(name, "list_windows" | "get_window_state") {
                closed
                    .map_err(|_| deadline_error())?
                    .map_err(|e| failure("close Cua Driver connection", e))?;
            }
            Ok(DriverReply { response, observed })
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(ToolError::Cancelled),
            result = operation => result,
        }
    }
}

struct DriverReply {
    response: CallToolResult,
    observed: Option<Result<CallToolResult, ToolError>>,
}

fn deadline_error() -> ToolError {
    ToolError::LimitExceeded(
        "Cua Driver exceeded 30 seconds. Inspect the window before repeating an action.".into(),
    )
}

fn window_query(pid: u64, wid: u64, screenshot: bool) -> Map<String, Value> {
    Map::from_iter([
        ("pid".into(), pid.into()),
        ("window_id".into(), wid.into()),
        ("include_accessibility_tree".into(), true.into()),
        ("include_screenshot".into(), screenshot.into()),
    ])
}

async fn prepare_pointer(
    client: &rmcp::Peer<rmcp::RoleClient>,
    name: &str,
    arguments: &mut Map<String, Value>,
) -> Result<(), ToolError> {
    // The driver's window geometry and accessibility tokens live in its MCP session.

    let row = arguments.remove("row");
    let pixels = row.is_none();
    let query = serde_json::json!({
        "pid": arguments.get("pid"), "window_id": arguments.get("window_id"),
        "include_screenshot": pixels, "include_accessibility_tree": !pixels
    });
    let snapshot = client
        .call_tool(CallToolRequestParams::new("get_window_state").with_arguments(object(query)?))
        .await
        .map_err(|e| failure("read target window before input", e))?;
    let state = checked(snapshot)?
        .structured_content
        .ok_or_else(|| invalid("Missing window snapshot"))?;
    if state.get("pid") != arguments.get("pid")
        || state.get("window_id") != arguments.get("window_id")
    {
        return Err(invalid(
            "The driver returned a different window. List windows again.",
        ));
    }
    if let Some(row) = row {
        let label = arguments.remove("name");
        let token = element(&state, row.as_u64(), label.as_ref().and_then(Value::as_str))?;
        arguments.insert("element_token".into(), token.into());
    } else {
        if let Some(size) = PixelSize::reported(&state) {
            size.check_points(arguments)?;
        }
        if name == "click"
            && let Some(id) = state.get("capture_id").and_then(Value::as_str)
        {
            arguments.insert("capture_id".into(), id.into());
        }
    }
    Ok(())
}
impl ComputerBackend for CuaDriver {
    fn is_available(&self) -> bool {
        find_launcher(&self.program).is_some()
    }

    fn act<'a>(
        &'a self,
        input: ComputerActInput,
        cancel: &'a CancellationToken,
    ) -> ComputerFuture<'a, ComputerActResult> {
        Box::pin(async move {
            let (pid, wid) = window_key(&input.window_id)?;
            let (method, fields) = input.action.request()?;
            let mut args = object(fields)?;
            if let Some(mode) = input.delivery_mode {
                if method == "set_window_frame" {
                    return Err(ToolError::InvalidInput(
                        "Omit delivery_mode for set_window_frame. Inspect the window to check its frame.".into(),
                    ));
                }
                args.insert("delivery_mode".into(), serde_json::json!(mode));
            }
            args.insert("pid".into(), pid.into());
            args.insert("window_id".into(), wid.into());
            let screenshot = matches!(input.observe, Some(ComputerObservation::Screenshot));
            let query = input.observe.map(|_| window_query(pid, wid, screenshot));
            let DriverReply { response, observed } = self.call(method, args, query, cancel).await?;
            let data = response.structured_content.as_ref();
            let field = |name: &str| data.and_then(|v| v[name].as_str());
            let effect = field("effect").map(|s| s.chars().take(100).collect());
            let summary = field("summary")
                .or_else(|| {
                    response
                        .content
                        .iter()
                        .find_map(|p| p.as_text())
                        .map(|p| p.text.as_str())
                })
                .unwrap_or("Action sent.");
            // Cua hints can point to MCP-only tools such as verify_state or run_steps.
            let mut message = desktop_summary(summary);
            if observed.is_none() && field("hint").is_some() {
                let next = if method == "set_window_frame" {
                    "Check the window frame with computer_inspect_window before resizing again."
                } else {
                    "Check the result with computer_inspect_window before repeating input."
                };
                message.push(' ');
                message.push_str(next);
            }
            let mut text = message.clone();
            let mut state = None;
            if let Some(read) = observed {
                let inspect = ComputerInspectWindowInput {
                    window_id: input.window_id.clone(),
                    include_screenshot: screenshot,
                    coordinate_grid: false,
                };
                match read.and_then(|r| observation(inspect, (pid, wid), r)) {
                    Ok(result) => {
                        text.push_str("\nWindow after this action\n");
                        text.push_str(&result.text);
                        state = Some(result.data);
                    }
                    Err(e) => {
                        let _ = write!(
                            message,
                            " Follow-up observation failed: {e}. Use computer_inspect_window to check the outcome before sending more input."
                        );
                        text.clone_from(&message);
                    }
                }
            }
            Ok(Output::new(
                ComputerActResult {
                    window_id: input.window_id,
                    effect,
                    message,
                    observation: state,
                },
                text,
            ))
        })
    }

    fn list_windows<'a>(
        &'a self,
        _arguments: ComputerListWindowsInput,
        cancel: &'a CancellationToken,
    ) -> ComputerFuture<'a, ComputerListWindowsResult> {
        Box::pin(async move {
            let response = self
                .call(
                    "list_windows",
                    Map::from_iter([("on_screen_only".into(), true.into())]),
                    None,
                    cancel,
                )
                .await?;
            window_list(response.response)
        })
    }

    fn inspect_window<'a>(
        &'a self,
        arguments: ComputerInspectWindowInput,
        cancel: &'a CancellationToken,
    ) -> ComputerFuture<'a, ComputerInspectWindowResult> {
        Box::pin(async move {
            let (pid, wid) = window_key(&arguments.window_id)?;
            let args = window_query(pid, wid, arguments.include_screenshot);
            let response = self
                .call("get_window_state", args, None, cancel)
                .await?
                .response;
            if arguments.coordinate_grid {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => Err(ToolError::Cancelled),
                    result = tokio::task::spawn_blocking(move || observation(arguments, (pid, wid), response)) =>
                        result.map_err(|e| failure("render window coordinate grid", e))?,
                }
            } else {
                observation(arguments, (pid, wid), response)
            }
        })
    }
}

fn checked(response: CallToolResult) -> Result<CallToolResult, ToolError> {
    if response.is_error == Some(true) {
        if response
            .structured_content
            .as_ref()
            .and_then(|s| s["code"].as_str())
            == Some("background_unavailable")
        {
            return Err(ToolError::UnsupportedResource(
                "This control cannot receive this input in the background. Retry computer_act on the same window with delivery_mode set to foreground alongside window_id. This brings the window forward. For a Chromium address bar, use foreground press_key for Ctrl+L on Linux/Windows (Cmd+L on macOS), then foreground type_text.".into(),
            ));
        }
        let message = response
            .content
            .iter()
            .find_map(|part| part.as_text())
            .map_or("Desktop call failed", |part| part.text.as_str());
        return Err(ToolError::UnsupportedResource(desktop_summary(message)));
    }
    Ok(response)
}

// Keep the reported outcome. The separate MCP "Next:" instructions target Cua's native API.
fn desktop_summary(message: &str) -> String {
    let summary = message.split("\nNext:").next().unwrap_or(message);
    summary
        .chars()
        .take(768)
        .collect::<String>()
        .replace("verify_state", "computer_inspect_window")
}

fn object(v: Value) -> Result<Map<String, Value>, ToolError> {
    if let Value::Object(map) = v {
        Ok(map)
    } else {
        Err(invalid("Invalid desktop arguments"))
    }
}

fn element(state: &Value, row: Option<u64>, name: Option<&str>) -> Result<String, ToolError> {
    let changed = || {
        ToolError::InvalidInput(
            "The accessibility row or its name changed. Inspect the window again before clicking."
                .into(),
        )
    };
    let row = row.ok_or_else(changed)?;
    let name = name.ok_or_else(changed)?;
    let prefix = format!("[{row}] ");
    let matches = state["tree_markdown"]
        .as_str()
        .unwrap_or_default()
        .lines()
        .any(|line| {
            let Some(label) = line
                .trim_start()
                .strip_prefix("- ")
                .unwrap_or(line.trim_start())
                .strip_prefix(&prefix)
                .and_then(|rest| rest.find('"').and_then(|i| rest.get(i..)))
            else {
                return false;
            };
            serde_json::Deserializer::from_str(label)
                .into_iter::<String>()
                .next()
                .is_some_and(|v| v.is_ok_and(|n| n == name))
        });
    if !matches {
        return Err(changed());
    }
    let snapshot = state["snapshot_id"].as_str().ok_or_else(changed)?;
    Ok(format!("{snapshot}:{row}"))
}

fn installed(program: &str) -> Option<PathBuf> {
    let name = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    find_launcher(&name).or_else(|| {
        let path = PathBuf::from(std::env::var_os("HOME")?)
            .join(".local/bin")
            .join(name);
        (path.is_absolute() && executable(&path)).then_some(path)
    })
}

fn executable(path: &Path) -> bool {
    path.metadata().is_ok_and(|meta| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            meta.is_file() && meta.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            meta.is_file()
        }
    })
}

fn find_launcher(program: &str) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.components().count() > 1 || path.is_absolute() {
        return executable(path).then(|| path.to_owned());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(path))
        .find_map(|candidate| {
            if executable(&candidate) {
                return Some(candidate);
            }
            #[cfg(windows)]
            if candidate.extension().is_none() {
                let exe = candidate.with_extension("exe");
                if executable(&exe) {
                    return Some(exe);
                }
            }
            None
        })
}

fn window_list(response: CallToolResult) -> Result<Output<ComputerListWindowsResult>, ToolError> {
    let listed: Listed = structured(response.structured_content)?;
    let mut truncated = listed.windows.len() > MAX_WINDOWS;
    let mut windows = Vec::new();
    let mut lines = Vec::new();
    let mut bytes = 0;
    for w in listed.windows.into_iter().take(MAX_WINDOWS) {
        let window = ComputerWindow {
            window_id: format!("{}:{}", w.pid, w.window_id),
            application: w.app_name,
            title: w.title,
        };
        let line = serde_json::to_string(&window).map_err(|e| failure("encode window list", e))?;
        bytes += line.len() + 1;
        if bytes > MAX_TEXT {
            truncated = true;
            break;
        }
        lines.push(line);
        windows.push(window);
    }
    if windows.is_empty() && !truncated {
        lines.push("No visible windows.".into());
    }
    if truncated {
        lines.push("[window list truncated]".into());
    }
    Ok(Output::new(
        ComputerListWindowsResult { windows, truncated },
        lines.join("\n"),
    ))
}

fn observation(
    input: ComputerInspectWindowInput,
    key: (u64, u64),
    response: CallToolResult,
) -> Result<Output<ComputerInspectWindowResult>, ToolError> {
    let state: State = structured(response.structured_content)?;
    if (state.pid, state.window_id) != key {
        return Err(invalid(
            "driver returned a different window; list windows again",
        ));
    }
    let mut tree = state.tree_markdown;
    let truncated = state.truncated || tree.len() > MAX_TEXT;
    tree.truncate(tree.floor_char_boundary(MAX_TEXT));
    let mut notes = Vec::new();
    let screenshot = if input.include_screenshot {
        let (image, size) = screenshot(response.content, input.coordinate_grid)?;
        notes.push(size.guidance());
        if input.coordinate_grid {
            notes.push("Use the grid labels for click coordinates. Follow the target down to read x and across to the right to read y. The rulers lie outside the window.".into());
        } else if state.degraded || state.elements_complete == Some(false) {
            notes.push("For aiming at a visible control, inspect with include_screenshot=true and coordinate_grid=true.".into());
        }
        Some(image)
    } else {
        None
    };
    if state.degraded || state.elements_complete == Some(false) {
        notes.push(
            "Partial accessibility tree. Some visible controls may have no named row.".into(),
        );
    }
    if let Some(frame) = window_frame(&state.window_bounds) {
        notes.push(frame);
    }
    notes.push(tree.clone());
    if truncated {
        notes.push("[accessibility tree truncated]".into());
    }
    let text = notes.join("\n");
    Ok(Output::new(
        ComputerInspectWindowResult {
            window_id: input.window_id,
            accessibility_tree: tree,
            truncated,
            screenshot,
        },
        text,
    ))
}

fn window_frame(bounds: &Value) -> Option<String> {
    let x = bounds.get("x")?.as_f64()?;
    let y = bounds.get("y")?.as_f64()?;
    let width = bounds.get("width")?.as_f64()?;
    let height = bounds.get("height")?.as_f64()?;
    Some(format!(
        "Window frame in desktop units: x={x}, y={y}, width={width}, height={height}."
    ))
}

fn window_key(id: &str) -> Result<(u64, u64), ToolError> {
    id.split_once(':')
        .and_then(|(p, w)| Some((p.parse().ok()?, w.parse().ok()?)))
        .ok_or_else(|| ToolError::InvalidInput("use a window_id from computer_list_windows".into()))
}

fn screenshot(
    parts: Vec<ContentBlock>,
    grid: bool,
) -> Result<(ImagePayload, PixelSize), ToolError> {
    let image = parts
        .into_iter()
        .find_map(|part| {
            if let ContentBlock::Image(image) = part {
                Some(image)
            } else {
                None
            }
        })
        .ok_or_else(|| invalid("driver did not return the requested screenshot"))?;
    if image.data.len() > MAX_IMAGE.div_ceil(3) * 4 {
        return Err(ToolError::LimitExceeded(
            "window screenshot exceeds 4 MiB".into(),
        ));
    }
    let image_bytes = STANDARD
        .decode(&image.data)
        .map_err(|_| invalid("invalid screenshot encoding"))?;
    if image_bytes.len() > MAX_IMAGE {
        return Err(ToolError::LimitExceeded(
            "window screenshot exceeds 4 MiB".into(),
        ));
    }
    if image.mime_type != "image/png" {
        return Err(invalid("expected a PNG window screenshot"));
    }
    let size =
        PixelSize::png(&image_bytes).ok_or_else(|| invalid("missing PNG screenshot dimensions"))?;
    Ok((
        ImagePayload {
            mime_type: ImageMime::Png,
            base64: if grid {
                STANDARD.encode(grid::render(&image_bytes, &size)?)
            } else {
                image.data
            },
        },
        size,
    ))
}

fn structured<T: DeserializeOwned>(body: Option<Value>) -> Result<T, ToolError> {
    serde_json::from_value(body.unwrap_or(Value::Null))
        .map_err(|e| failure("read structured Cua Driver observation", e))
}

fn invalid(message: &str) -> ToolError {
    ToolError::UnsupportedResource(message.into())
}
fn failure(operation: &'static str, err: impl std::fmt::Display) -> ToolError {
    ToolError::Io {
        operation,
        source: io::Error::other(err.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn response(state: Value, content: Vec<Value>) -> CallToolResult {
        let mut result = CallToolResult::structured(state);
        result.content = serde_json::from_value(Value::Array(content)).unwrap();
        result
    }

    fn inspect_input(capture: bool) -> ComputerInspectWindowInput {
        ComputerInspectWindowInput {
            window_id: "12:34".into(),
            include_screenshot: capture,
            coordinate_grid: false,
        }
    }

    #[test]
    fn listing_exposes_handles_and_reports_clipping() {
        let windows = vec![
            json!({"window_id":34,"pid":12,"app_name":"Editor","title":"draft"});
            MAX_WINDOWS + 1
        ];
        let list = window_list(response(json!({"windows":windows}), vec![])).unwrap();
        assert_eq!(list.data.windows.len(), MAX_WINDOWS);
        assert!(list.data.truncated);
        let first = list.data.windows.first().unwrap();
        assert_eq!(first.window_id, "12:34");
        assert_eq!(window_key(&first.window_id).unwrap(), (12, 34));
        assert!(window_key("nonnumeric").is_err());
    }

    #[test]
    fn observation_checks_window_and_capture_choice() {
        let state = json!({"pid":12,"window_id":34,"tree_markdown":"selected: draft"});
        let unexpected = json!({"type":"image","mimeType":"image/png","data":"bad image"});
        let read = observation(
            inspect_input(false),
            (12, 34),
            response(state.clone(), vec![unexpected]),
        )
        .unwrap();
        assert_eq!(read.text, "selected: draft");
        assert!(read.data.screenshot.is_none());
        assert!(
            observation(
                inspect_input(true),
                (12, 34),
                response(state.clone(), vec![])
            )
            .is_err()
        );
        assert!(observation(inspect_input(false), (12, 35), response(state, vec![])).is_err());
    }

    #[test]
    fn screenshot_geometry_and_partial_tree_reach_model_text() {
        let state = json!({"pid":12,"window_id":34,"tree_markdown":"window","elements_complete":false,
            "window_bounds":{"x":100,"y":56,"width":150,"height":215}});
        // The encoded screenshot can have more pixels than there are desktop units.
        let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        header.extend(300u32.to_be_bytes());
        header.extend(430u32.to_be_bytes());
        let image = json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(&header)});
        let result =
            observation(inspect_input(true), (12, 34), response(state, vec![image])).unwrap();
        assert!(
            result
                .text
                .contains("300 x 430 pixels (x=0..299, y=0..429)")
        );
        assert!(result.text.contains("x=100, y=56, width=150, height=215"));
        assert!(result.text.contains("Partial accessibility tree"));
        assert_eq!(result.data.accessibility_tree, "window");
    }

    #[test]
    fn last_pixel_is_valid_and_off_window_drag_names_the_current_bounds() {
        let size =
            PixelSize::reported(&json!({"screenshot_width":300,"screenshot_height":400})).unwrap();
        assert!(
            size.check_points(&object(json!({"x":299,"y":399})).unwrap())
                .is_ok()
        );
        let error = size
            .check_points(&object(json!({"from_x":1,"from_y":2,"to_x":270,"to_y":405})).unwrap())
            .unwrap_err();
        assert!(error.to_string().contains("(270, 405)"));
        assert!(error.to_string().contains("x=0..299, y=0..399"));
    }

    #[test]
    fn long_tree_is_clipped_on_a_character_boundary() {
        let tree = format!("{}é", "x".repeat(MAX_TEXT - 1));
        let state = json!({"pid":12,"window_id":34,"tree_markdown":tree});
        let read = observation(inspect_input(false), (12, 34), response(state, vec![])).unwrap();
        assert!(read.data.truncated);
        assert_eq!(read.data.accessibility_tree.len(), MAX_TEXT - 1);
    }

    #[tokio::test]
    async fn cancelled_call_does_not_start_driver() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let driver = CuaDriver::new("unavailable-test-driver".into(), vec![]);
        assert!(!driver.is_available());
        let binary = std::env::current_exe().expect("test executable");
        assert!(CuaDriver::new(binary.display().to_string(), vec![]).is_available());
        assert!(matches!(
            driver
                .list_windows(ComputerListWindowsInput {}, &cancel)
                .await,
            Err(ToolError::Cancelled)
        ));
    }
}
