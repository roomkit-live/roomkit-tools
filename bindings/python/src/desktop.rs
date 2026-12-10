//! Python bindings for the host's own desktop and the desktop assistance tools.
use pyo3::prelude::*;
use roomkit_tools_desktop::{
    ActiveWindowTool, AppListTool, AppOpenTool, AudioVolumeTool, CameraCaptureTool, CameraListTool,
    ClipboardPasteTool, ClipboardReadTool, ClipboardWriteTool, DesktopBackend, DesktopLimits,
    LocalDesktop, MediaControlTool, ScreenCaptureTool, SelectedTextTool, TimerCancelTool,
    TimerListTool, TimerStartTool,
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
    #[pyo3(signature = (options_json, timer_shortcut=None))]
    fn new(options_json: &str, timer_shortcut: Option<String>) -> PyResult<Self> {
        let limits: DesktopLimits = serde_json::from_str(options_json)
            .map_err(|e| InvalidInputError::new_err(e.to_string()))?;
        let mut desktop = LocalDesktop::new()
            .with_limits(limits)
            .map_err(|e| tool_error(&e))?;
        if let Some(name) = timer_shortcut {
            desktop = desktop
                .with_timer_shortcut(name)
                .map_err(|e| tool_error(&e))?;
        }
        Ok(Self {
            backend: Arc::new(desktop),
        })
    }

    fn is_available(&self) -> bool {
        self.backend.is_available()
    }

    fn supports(&self, tool: &str) -> bool {
        self.backend.supports(tool)
    }

    #[staticmethod]
    fn definition_json(name: &str) -> PyResult<String> {
        let definition = match name {
            "screen_capture" => ScreenCaptureTool::definition(),
            "camera_list" => CameraListTool::definition(),
            "camera_capture" => CameraCaptureTool::definition(),
            "clipboard_read" => ClipboardReadTool::definition(),
            "clipboard_write" => ClipboardWriteTool::definition(),
            "clipboard_paste" => ClipboardPasteTool::definition(),
            "active_window" => ActiveWindowTool::definition(),
            "selected_text" => SelectedTextTool::definition(),
            "audio_volume" => AudioVolumeTool::definition(),
            "media_control" => MediaControlTool::definition(),
            "timer_start" => TimerStartTool::definition(),
            "timer_list" => TimerListTool::definition(),
            "timer_cancel" => TimerCancelTool::definition(),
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
                "camera_list" => serve!(CameraListTool),
                "camera_capture" => serve!(CameraCaptureTool),
                "clipboard_read" => serve!(ClipboardReadTool),
                "clipboard_write" => serve!(ClipboardWriteTool),
                "clipboard_paste" => serve!(ClipboardPasteTool),
                "active_window" => serve!(ActiveWindowTool),
                "selected_text" => serve!(SelectedTextTool),
                "audio_volume" => serve!(AudioVolumeTool),
                "media_control" => serve!(MediaControlTool),
                "timer_start" => serve!(TimerStartTool),
                "timer_list" => serve!(TimerListTool),
                "timer_cancel" => serve!(TimerCancelTool),
                "app_list" => serve!(AppListTool),
                "app_open" => serve!(AppOpenTool),
                _ => return Err(InvalidInputError::new_err("unknown desktop tool")),
            }
            .map_err(|e| ToolError::new_err(e.to_string()))
        })
    }
}
