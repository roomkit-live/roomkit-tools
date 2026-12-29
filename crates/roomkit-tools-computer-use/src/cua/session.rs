//! One Cua stdio peer. Dropping an unfinished exchange terminates its process.
use super::{CuaDriver, checked, failure, invalid, prepare_window};
use rmcp::{
    RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult, ClientConfig, ProtocolVersion},
    service::RunningService,
};
use roomkit_tools_core::ToolError;
use serde_json::{Map, Value};
use std::{process::Stdio, time::Duration};
use tokio::{
    process::{Child, Command},
    time::{Instant, timeout_at},
};
use tokio_util::sync::CancellationToken;

pub(super) struct Session {
    client: RunningService<RoleClient, ClientConfig>,
    _child: Child,
}

pub(super) struct DriverReply {
    pub response: CallToolResult,
    pub observed: Option<Result<CallToolResult, ToolError>>,
}

fn deadline_error() -> ToolError {
    ToolError::LimitExceeded(
        "Cua Driver exceeded 30 seconds. Inspect the target before repeating an action.".into(),
    )
}

// Construct the operation inside the timeout so the enclosing future only
// stores its captures alongside the running operation.
pub(super) async fn bounded<T>(
    cancel: &CancellationToken,
    operation: impl AsyncFnOnce() -> Result<T, ToolError>,
) -> Result<T, ToolError> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(ToolError::Cancelled),
        result = tokio::time::timeout(Duration::from_secs(30), operation()) =>
            result.map_err(|_| deadline_error())?,
    }
}

#[cfg(target_os = "linux")]
fn configure_linux(command: &mut Command) {
    // Advertising a screen reader over AT-SPI can start Orca on the user's desktop.
    command.env("CUA_DRIVER_RS_DISABLE_A11Y_ADVERTISE", "1");
    // Without this opt-in Cua can return an empty list even on a native Wayland desktop.
    let wayland = match std::env::var("XDG_SESSION_TYPE").as_deref() {
        Ok("wayland") => true,
        Ok("x11") => false,
        _ => std::env::var_os("WAYLAND_DISPLAY").is_some_and(|s| !s.is_empty()),
    };
    if wayland && std::env::var_os("CUA_DRIVER_RS_ENABLE_WAYLAND").is_none() {
        command.env("CUA_DRIVER_RS_ENABLE_WAYLAND", "1");
    }
}

impl Session {
    pub(super) async fn open(driver: &CuaDriver) -> Result<Self, ToolError> {
        let mut command = Command::new(&driver.program);
        #[cfg(target_os = "linux")]
        configure_linux(&mut command);
        let mut child = command
            .args(&driver.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|source| ToolError::Io {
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
        Ok(Self {
            client,
            _child: child,
        })
    }

    pub(super) async fn send(
        &self,
        name: &'static str,
        arguments: Map<String, Value>,
    ) -> Result<CallToolResult, ToolError> {
        let response = self
            .client
            .call_tool(CallToolRequestParams::new(name).with_arguments(arguments))
            .await
            .map_err(|e| failure("call Cua Driver", e))?;
        checked(response)
    }
}

impl CuaDriver {
    pub(super) async fn call(
        &self,
        name: &'static str,
        mut arguments: Map<String, Value>,
        after: Option<Map<String, Value>>,
        cancel: &CancellationToken,
    ) -> Result<DriverReply, ToolError> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let (session, response) = bounded(cancel, async || {
            let _guard = if matches!(name, "list_windows" | "get_window_state") {
                None
            } else {
                let mut desktop = self.desktop.lock().await;
                desktop.invalidate();
                Some(desktop)
            };
            let session = Session::open(self).await?;
            if matches!(name, "click" | "drag" | "scroll" | "bring_to_front") {
                prepare_window(&session, name, &mut arguments).await?;
            }
            if cancel.is_cancelled() {
                return Err(ToolError::Cancelled);
            }
            let response = session.send(name, arguments).await?;
            Ok((session, response))
        })
        .await?;
        // After dispatch, a timeout or cancellation of the read must not lose the receipt.
        let observed = if let Some(query) = after {
            Some(tokio::select! {
                biased;
                () = cancel.cancelled() => Err(ToolError::Cancelled),
                read = timeout_at(deadline, session.send("get_window_state", query)) =>
                    read.unwrap_or_else(|_| Err(deadline_error())),
            })
        } else {
            None
        };
        if matches!(name, "list_windows" | "get_window_state") {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(ToolError::Cancelled),
                closed = timeout_at(deadline, session.client.cancel()) => {
                    closed.map_err(|_| deadline_error())?.map_err(|e| failure("close Cua Driver connection", e))?;
                }
            }
        }
        Ok(DriverReply { response, observed })
    }
}
