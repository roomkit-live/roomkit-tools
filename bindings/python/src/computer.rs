//! Python bindings for host-selected computer backends.
use pyo3::prelude::*;
use roomkit_tools_computer_use::{
    ComputerActTool, ComputerBackend, ComputerInspectWindowTool, ComputerListWindowsTool,
    CuaDriver, NativeDriver, NativeMouse,
};
use std::sync::Arc;

use super::{Cancellation, InvalidInputError, ToolError, tool_error};

#[pyclass(name = "_ComputerDriver", frozen, module = "roomkit_tools._native")]
#[derive(Clone, Debug)]
pub(super) struct PythonComputerDriver {
    backend: Arc<dyn ComputerBackend>,
    local: Option<NativeDriver>,
    cua: Option<CuaDriver>,
}

impl PythonComputerDriver {
    fn cua(driver: CuaDriver) -> Self {
        Self {
            local: None,
            backend: Arc::new(driver.clone()),
            cua: Some(driver),
        }
    }
}

#[pymethods]
impl PythonComputerDriver {
    #[new]
    fn new(program: String, args: Vec<String>) -> Self {
        Self::cua(CuaDriver::new(program, args))
    }

    #[staticmethod]
    fn native() -> Self {
        let driver = NativeDriver::new();
        Self {
            backend: Arc::new(driver.clone()),
            local: Some(driver),
            cua: None,
        }
    }

    fn enable_control(&self, window_id: &str) -> PyResult<()> {
        self.local
            .as_ref()
            .ok_or_else(|| InvalidInputError::new_err("Expected the native driver"))?
            .enable_control(window_id)
            .map_err(|e| tool_error(&e))
    }

    fn keyboard_target<'py>(
        &self,
        py: Python<'py>,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let driver = self
            .local
            .clone()
            .ok_or_else(|| InvalidInputError::new_err("Expected the native driver"))?;
        let token = cancellation.token.clone();
        crate::runtime::future_into_py(py, async move {
            driver
                .keyboard_target(&token)
                .await
                .map(|value| value.to_string())
                .map_err(|e| tool_error(&e))
        })
    }

    fn cursor_events(&self) -> PyResult<String> {
        let driver = self
            .local
            .as_ref()
            .ok_or_else(|| InvalidInputError::new_err("Expected the native driver"))?;
        serde_json::to_string(&driver.cursor_events())
            .map_err(|e| InvalidInputError::new_err(e.to_string()))
    }

    fn stop(&self) {
        if let Some(driver) = &self.local {
            driver.stop();
        }
    }

    #[staticmethod]
    fn detect_local() -> Option<Self> {
        CuaDriver::detect_local().map(Self::cua)
    }

    #[staticmethod]
    fn for_space(space: &str) -> PyResult<Self> {
        CuaDriver::for_space(space)
            .map(Self::cua)
            .map_err(|e| tool_error(&e))
    }

    fn is_available(&self) -> bool {
        self.backend.is_available()
    }

    #[staticmethod]
    fn definition_json(name: &str) -> PyResult<String> {
        let definition = match name {
            "computer_list_windows" => ComputerListWindowsTool::definition(),
            "computer_act" => ComputerActTool::definition(),
            "computer_inspect_window" => ComputerInspectWindowTool::definition(),
            _ => return Err(InvalidInputError::new_err("unknown computer tool")),
        };
        serde_json::to_string(&definition).map_err(|e| ToolError::new_err(e.to_string()))
    }

    fn call<'py>(
        &self,
        py: Python<'py>,
        name: String,
        arguments_json: String,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let token = cancellation.token.clone();
        let backend = Arc::clone(&self.backend);
        let cua = self.cua.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            match name.as_str() {
                "capture_desktop" | "act_desktop" | "close_desktop" => {
                    return call_desktop(cua, &name, &arguments_json, &token).await;
                }
                "computer_act" => {
                    let input = serde_json::from_str(&arguments_json)
                        .map_err(|e| InvalidInputError::new_err(e.to_string()))?;
                    let result = ComputerActTool::new(backend)
                        .call(input, &token)
                        .await
                        .map_err(|e| tool_error(&e))?;
                    serde_json::to_string(&result)
                }
                "computer_list_windows" => {
                    let input = serde_json::from_str(&arguments_json)
                        .map_err(|e| InvalidInputError::new_err(e.to_string()))?;
                    let result = ComputerListWindowsTool::new(backend)
                        .call(input, &token)
                        .await
                        .map_err(|e| tool_error(&e))?;
                    serde_json::to_string(&result)
                }
                "computer_inspect_window" => {
                    let input = serde_json::from_str(&arguments_json)
                        .map_err(|e| InvalidInputError::new_err(e.to_string()))?;
                    let result = ComputerInspectWindowTool::new(backend)
                        .call(input, &token)
                        .await
                        .map_err(|e| tool_error(&e))?;
                    serde_json::to_string(&result)
                }
                _ => return Err(InvalidInputError::new_err("unknown computer tool")),
            }
            .map_err(|e| ToolError::new_err(e.to_string()))
        })
    }
}

async fn call_desktop(
    driver: Option<CuaDriver>,
    name: &str,
    arguments: &str,
    token: &tokio_util::sync::CancellationToken,
) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        sequence: u64,
        action: serde_json::Value,
    }

    let driver = driver.ok_or_else(|| InvalidInputError::new_err("Expected Cua Driver"))?;
    let value = match name {
        "capture_desktop" => driver.capture_desktop(token).await,
        "act_desktop" => {
            let input: Input = serde_json::from_str(arguments)
                .map_err(|e| InvalidInputError::new_err(e.to_string()))?;
            driver
                .act_desktop(input.sequence, input.action, token)
                .await
        }
        "close_desktop" => {
            driver.close_desktop().await;
            return Ok("null".into());
        }
        _ => return Err(InvalidInputError::new_err("unknown desktop operation")),
    }
    .map_err(|e| tool_error(&e))?;
    Ok(value.to_string())
}

#[pyclass(name = "_NativeMouse", frozen, module = "roomkit_tools._native")]
pub(super) struct PythonMouse(NativeMouse);

#[pymethods]
impl PythonMouse {
    #[new]
    fn new() -> Self {
        Self(NativeMouse::new())
    }

    fn stop(&self) {
        self.0.stop();
    }

    fn cursor_events(&self) -> PyResult<String> {
        serde_json::to_string(&self.0.cursor_events())
            .map_err(|e| InvalidInputError::new_err(e.to_string()))
    }

    fn call<'py>(
        &self,
        py: Python<'py>,
        cancellation: &Cancellation,
        pixel: Option<[u32; 4]>,
        action: Option<(String, u8)>,
        label: Option<String>,
        scroll: Option<(String, i32, i32)>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let mouse = self.0.clone();
        let token = cancellation.token.clone();
        crate::runtime::future_into_py(py, async move {
            if let Some((id, dx, dy)) = scroll {
                if pixel.is_some() || action.is_some() || label.is_some() {
                    return Err(InvalidInputError::new_err("Choose one mouse operation"));
                }
                return mouse
                    .scroll(&id, dx, dy, &token)
                    .await
                    .map(|value| value.to_string())
                    .map_err(|e| tool_error(&e));
            }
            let value = match (pixel, action, label) {
                (None, None, None) => mouse.dock_items(&token).await,
                (None, None, Some(name)) => mouse.label_target(&name, &token).await,
                (Some([x, y, w, h]), None, None) => mouse.target(x, y, w, h, &token).await,
                (None, Some((id, clicks @ 0..=1)), None) => {
                    mouse.perform(&id, clicks == 1, &token).await
                }
                (None, Some((id, 2)), None) => mouse.double_click(&id, &token).await,
                _ => return Err(InvalidInputError::new_err("Choose one mouse operation")),
            }
            .map_err(|e| tool_error(&e))?;
            Ok(value.to_string())
        })
    }
}
