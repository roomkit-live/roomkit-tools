//! Route lookup delegates policy, conversion and cancellation to Rust.
use super::{Cancellation, InvalidInputError, ToolError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_maps::{GetRouteInput, GraphHopper, Osrm, RouteBackend, RouteTool};
use std::sync::Arc;

#[pyclass(name = "_RouteBackend", frozen, module = "roomkit_tools._native")]
#[derive(Clone, Debug)]
pub(super) struct PythonRouteBackend {
    backend: Arc<dyn RouteBackend>,
}

#[pymethods]
impl PythonRouteBackend {
    #[staticmethod]
    fn osrm() -> Self {
        Self {
            backend: Arc::new(Osrm::new()),
        }
    }

    #[staticmethod]
    fn graphhopper(api_key: String) -> PyResult<Self> {
        let backend = GraphHopper::new(api_key).map_err(|e| tool_error(&e))?;
        Ok(Self {
            backend: Arc::new(backend),
        })
    }

    fn name(&self) -> &str {
        self.backend.name()
    }

    fn route<'py>(
        &self,
        py: Python<'py>,
        origin: String,
        destination: String,
        mode: String,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(&self.backend);
        let token = cancellation.token.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            let reading = backend
                .route(&origin, &destination, &mode, &token)
                .await
                .map_err(|e| tool_error(&e))?;
            serde_json::to_string(&reading)
                .map_err(|_| ToolError::new_err("Unable to serialize route reading"))
        })
    }
}

#[pyclass(name = "_RouteTool", frozen, module = "roomkit_tools._native")]
#[derive(Clone, Debug)]
pub(super) struct PythonRouteTool {
    tool: RouteTool,
}

#[pymethods]
impl PythonRouteTool {
    #[new]
    fn new(backend: &PythonRouteBackend) -> Self {
        Self {
            tool: RouteTool::new(Arc::clone(&backend.backend)),
        }
    }

    #[staticmethod]
    fn definition_json() -> PyResult<String> {
        serde_json::to_string(&RouteTool::definition())
            .map_err(|_| ToolError::new_err("Unable to serialize route definition"))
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
            let input: GetRouteInput = serde_json::from_str(&arguments_json).map_err(|_| {
                InvalidInputError::new_err("Expected origin, destination and optional mode")
            })?;
            let output = tool
                .get_route(input, &token)
                .await
                .map_err(|e| tool_error(&e))?;
            serde_json::to_string(&output)
                .map_err(|_| ToolError::new_err("Unable to serialize route output"))
        })
    }
}
