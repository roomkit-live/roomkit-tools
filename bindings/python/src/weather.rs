//! Weather lookup delegates policy, conversion and cancellation to Rust.
use super::{Cancellation, InvalidInputError, ToolError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_weather::{
    GetWeatherInput, OpenMeteo, OpenWeatherMap, WeatherBackend, WeatherTool,
};
use std::sync::Arc;

#[pyclass(name = "_WeatherBackend", frozen, module = "roomkit_tools._native")]
#[derive(Clone, Debug)]
pub(super) struct PythonWeatherBackend {
    backend: Arc<dyn WeatherBackend>,
}

#[pymethods]
impl PythonWeatherBackend {
    #[staticmethod]
    fn open_meteo() -> Self {
        Self {
            backend: Arc::new(OpenMeteo::new()),
        }
    }

    #[staticmethod]
    fn openweathermap(api_key: String) -> PyResult<Self> {
        let backend = OpenWeatherMap::new(api_key).map_err(|e| tool_error(&e))?;
        Ok(Self {
            backend: Arc::new(backend),
        })
    }

    fn name(&self) -> &str {
        self.backend.name()
    }

    fn read<'py>(
        &self,
        py: Python<'py>,
        location: String,
        language: String,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(&self.backend);
        let token = cancellation.token.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            let reading = backend
                .read(&location, &language, &token)
                .await
                .map_err(|e| tool_error(&e))?;
            serde_json::to_string(&reading)
                .map_err(|_| ToolError::new_err("Unable to serialize weather reading"))
        })
    }
}

#[pyclass(name = "_WeatherTool", frozen, module = "roomkit_tools._native")]
#[derive(Clone, Debug)]
pub(super) struct PythonWeatherTool {
    tool: WeatherTool,
}

#[pymethods]
impl PythonWeatherTool {
    #[new]
    #[pyo3(signature = (backend, default_location=None))]
    fn new(backend: &PythonWeatherBackend, default_location: Option<&str>) -> PyResult<Self> {
        let mut tool = WeatherTool::new(Arc::clone(&backend.backend));
        if let Some(location) = default_location {
            tool = tool
                .with_default_location(location)
                .map_err(|e| tool_error(&e))?;
        }
        Ok(Self { tool })
    }

    #[staticmethod]
    fn definition_json() -> PyResult<String> {
        serde_json::to_string(&WeatherTool::definition())
            .map_err(|_| ToolError::new_err("Unable to serialize weather definition"))
    }

    fn call<'py>(
        &self,
        py: Python<'py>,
        arguments_json: String,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let tool = self.tool.clone();
        let token = cancellation.token.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            let input: GetWeatherInput = serde_json::from_str(&arguments_json)
                .map_err(|e| InvalidInputError::new_err(e.to_string()))?;
            let output = tool
                .get_weather(input, &token)
                .await
                .map_err(|e| tool_error(&e))?;
            serde_json::to_string(&output)
                .map_err(|_| ToolError::new_err("Unable to serialize weather output"))
        })
    }
}
