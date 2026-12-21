mod desktop;
mod session;
#[cfg(test)]
mod tests;

use crate::{MAX_IMAGE, MAX_TEXT, capture::PixelSize, grid, window_list};
use session::{DriverReply, Session};

use std::{
    fmt::Write as _,
    io,
    path::{Path, PathBuf},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use rmcp::model::{CallToolResult, ContentBlock};
use roomkit_tools_core::{Output, ToolError};
use roomkit_tools_image::{ImageMime, ImagePayload};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::{
    ComputerActInput, ComputerActResult, ComputerBackend, ComputerFuture,
    ComputerInspectWindowInput, ComputerInspectWindowResult, ComputerListWindowsInput,
    ComputerListWindowsResult, ComputerObservation, ComputerWindow,
};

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
/// Window tools use short-lived MCP sessions. Host display captures share a session.
#[derive(Clone)]
pub struct CuaDriver {
    program: String,
    args: Vec<String>,
    desktop: std::sync::Arc<tokio::sync::Mutex<desktop::Desktop>>,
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
        let mut args = vec!["mcp".into()];
        if cfg!(target_os = "linux") {
            args.push("--direct".into());
        }
        Some(Self::new(path.to_str()?.to_owned(), args))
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
        Self {
            program,
            args,
            desktop: std::sync::Arc::default(),
        }
    }
}

fn window_query(pid: u64, wid: u64, screenshot: bool) -> Map<String, Value> {
    Map::from_iter([
        ("pid".into(), pid.into()),
        ("window_id".into(), wid.into()),
        ("include_accessibility_tree".into(), true.into()),
        ("include_screenshot".into(), screenshot.into()),
    ])
}

async fn prepare_window(
    session: &Session,
    name: &str,
    arguments: &mut Map<String, Value>,
) -> Result<(), ToolError> {
    // The driver's window geometry and accessibility tokens live in its MCP session.
    let row = arguments.remove("row");
    let pixels = row.is_none() && name != "bring_to_front";
    let query = serde_json::json!({
        "pid": arguments.get("pid"), "window_id": arguments.get("window_id"),
        "include_screenshot": pixels, "include_accessibility_tree": !pixels
    });
    let snapshot = session.send("get_window_state", object(query)?).await?;
    let state = snapshot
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
    } else if pixels {
        let (_, size) = window_screenshot(&state, snapshot.content, false)?;
        size.check_points(arguments)?;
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
                if matches!(method, "set_window_frame" | "bring_to_front") {
                    return Err(ToolError::InvalidInput(
                        "Omit delivery_mode for set_window_frame or focus_window.".into(),
                    ));
                }
                args.insert("delivery_mode".into(), serde_json::json!(mode));
            }
            args.insert("pid".into(), pid.into());
            args.insert("window_id".into(), wid.into());
            let screenshot = matches!(input.observe, Some(ComputerObservation::Screenshot));
            let query = input.observe.map(|_| window_query(pid, wid, screenshot));
            let reply = self.call(method, args, query, cancel).await?;
            Ok(action_result(
                input.window_id,
                (pid, wid),
                method,
                screenshot,
                reply,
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
            driver_windows(response.response)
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

fn window_receipt(
    response: &CallToolResult,
    (pid, wid): (u64, u64),
    method: &str,
    observing: bool,
) -> (Option<String>, String) {
    let data = response.structured_content.as_ref();
    if method == "bring_to_front"
        && data.is_some_and(|v| {
            v.get("window_id")
                .is_some_and(|id| id.as_u64() != Some(wid))
                || v.get("pid").is_some_and(|id| id.as_u64() != Some(pid))
        })
    {
        return (
            Some("unverifiable".into()),
            "The driver reported a different focus target. Check focus before sending input."
                .into(),
        );
    }
    let (effect, mut message) = receipt(response);
    if !observing && data.is_some_and(|v| v["hint"].is_string()) {
        let next = if method == "set_window_frame" {
            "Check the window frame with computer_inspect_window before resizing again."
        } else {
            "Check the result with computer_inspect_window before repeating input."
        };
        message.push(' ');
        message.push_str(next);
    }
    (effect, message)
}

fn action_result(
    window_id: String,
    key: (u64, u64),
    method: &str,
    screenshot: bool,
    DriverReply { response, observed }: DriverReply,
) -> Output<ComputerActResult> {
    let (effect, mut message) = window_receipt(&response, key, method, observed.is_some());
    let mut text = message.clone();
    let mut state = None;
    if let Some(read) = observed {
        let inspect = ComputerInspectWindowInput {
            window_id: window_id.clone(),
            include_screenshot: screenshot,
            coordinate_grid: false,
        };
        match read.and_then(|r| observation(inspect, key, r)) {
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
    Output::new(
        ComputerActResult {
            window_id,
            effect,
            message,
            observation: state,
        },
        text,
    )
}

fn receipt(response: &CallToolResult) -> (Option<String>, String) {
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
    (effect, desktop_summary(summary))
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
                "This control cannot receive this input in the background. Retry computer_act on the same window with delivery_mode set to foreground alongside window_id. This brings the window forward.".into(),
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

fn driver_windows(
    response: CallToolResult,
) -> Result<Output<ComputerListWindowsResult>, ToolError> {
    let listed: Listed = structured(response.structured_content)?;
    window_list(listed.windows.into_iter().map(|w| ComputerWindow {
        window_id: format!("{}:{}", w.pid, w.window_id),
        application: w.app_name,
        title: w.title,
    }))
}

fn observation(
    input: ComputerInspectWindowInput,
    key: (u64, u64),
    response: CallToolResult,
) -> Result<Output<ComputerInspectWindowResult>, ToolError> {
    let raw = response
        .structured_content
        .as_ref()
        .ok_or_else(|| invalid("Missing window snapshot"))?;
    if raw["pid"].as_u64() != Some(key.0) || raw["window_id"].as_u64() != Some(key.1) {
        return Err(invalid(
            "driver returned a different window; list windows again",
        ));
    }
    let capture = input
        .include_screenshot
        .then(|| window_screenshot(raw, response.content, input.coordinate_grid))
        .transpose()?;
    let state: State = structured(response.structured_content)?;
    let mut tree = state.tree_markdown;
    let truncated = state.truncated || tree.len() > MAX_TEXT;
    tree.truncate(tree.floor_char_boundary(MAX_TEXT));
    let mut notes = Vec::new();
    let screenshot = if let Some((image, size)) = capture {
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
        .filter(|(pid, wid)| (1..=u64::from(u32::MAX)).contains(pid) && *wid > 0)
        .ok_or_else(|| ToolError::InvalidInput("use a window_id from computer_list_windows".into()))
}

fn window_screenshot(
    state: &Value,
    parts: Vec<ContentBlock>,
    grid: bool,
) -> Result<(ImagePayload, PixelSize), ToolError> {
    if state["screenshot_frame_valid"] == false
        || !state["screenshot_error"].is_null()
        || state
            .get("coordinate_frame")
            .is_some_and(|frame| frame != "window")
    {
        return Err(invalid(
            "Cua could not verify the window capture. Check screen capture permissions and compositor support.",
        ));
    }
    let (image, size) = screenshot(parts, grid)?;
    if (state.get("screenshot_width").is_some() || state.get("screenshot_height").is_some())
        && PixelSize::reported(state).as_ref() != Some(&size)
    {
        return Err(invalid(
            "Window screenshot dimensions disagree with the driver.",
        ));
    }
    Ok((image, size))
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
        return Err(ToolError::LimitExceeded("screenshot exceeds 4 MiB".into()));
    }
    let image_bytes = STANDARD
        .decode(&image.data)
        .map_err(|_| invalid("invalid screenshot encoding"))?;
    if image_bytes.len() > MAX_IMAGE {
        return Err(ToolError::LimitExceeded("screenshot exceeds 4 MiB".into()));
    }
    if image.mime_type != "image/png" {
        return Err(invalid("expected a PNG screenshot"));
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
