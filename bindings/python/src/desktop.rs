//! Python bindings for the host's own desktop and the desktop assistance tools.
use pyo3::prelude::*;
use roomkit_tools_desktop::{
    AppListTool, AppOpenTool, ClipboardPasteTool, ClipboardReadTool, ClipboardWriteTool,
    DesktopBackend, DesktopLimits, LocalDesktop, ScreenCaptureTool,
};
use std::sync::Arc;

use super::{Cancellation, InvalidInputError, ToolError, tool_error};

#[pyclass(name = "_LocalDesktop", frozen, module = "roomkit_tools._native")]
#[derive(Clone, Debug)]
pub(super) struct PythonLocalDesktop {
    backend: Arc<LocalDesktop>,
}

#[pymethods]
impl PythonLocalDesktop {
    #[new]
    fn new(options_json: &str) -> PyResult<Self> {
        let limits: DesktopLimits = serde_json::from_str(options_json)
            .map_err(|e| InvalidInputError::new_err(e.to_string()))?;
        let desktop = LocalDesktop::new()
            .with_limits(limits)
            .map_err(|e| tool_error(&e))?;
        Ok(Self {
            backend: Arc::new(desktop),
        })
    }

    fn is_available(&self) -> bool {
        self.backend.is_available()
    }

    #[staticmethod]
    fn definition_json(name: &str) -> PyResult<String> {
        let definition = match name {
            "screen_capture" => ScreenCaptureTool::definition(),
            "clipboard_read" => ClipboardReadTool::definition(),
            "clipboard_write" => ClipboardWriteTool::definition(),
            "clipboard_paste" => ClipboardPasteTool::definition(),
            "app_list" => AppListTool::definition(),
            "app_open" => AppOpenTool::definition(),
            _ => return Err(InvalidInputError::new_err("unknown desktop tool")),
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
        let backend: Arc<dyn DesktopBackend> = self.backend.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            macro_rules! serve {
                ($tool:ident) => {{
                    let input = serde_json::from_str(&arguments_json)
                        .map_err(|e| InvalidInputError::new_err(e.to_string()))?;
                    let result = $tool::new(backend)
                        .call(input, &token)
                        .await
                        .map_err(|e| tool_error(&e))?;
                    serde_json::to_string(&result)
                }};
            }
            match name.as_str() {
                "screen_capture" => serve!(ScreenCaptureTool),
                "clipboard_read" => serve!(ClipboardReadTool),
                "clipboard_write" => serve!(ClipboardWriteTool),
                "clipboard_paste" => serve!(ClipboardPasteTool),
                "app_list" => serve!(AppListTool),
                "app_open" => serve!(AppOpenTool),
                _ => return Err(InvalidInputError::new_err("unknown desktop tool")),
            }
            .map_err(|e| ToolError::new_err(e.to_string()))
        })
    }
}
