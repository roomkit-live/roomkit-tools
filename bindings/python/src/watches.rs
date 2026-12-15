//! Native transitions shared with hosts that supply Python storage or sources.
use super::{Cancellation, InvalidInputError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_watches::{
    TwelveDataWatch, WatchBackend, WatchTool, checkable, commit_watch, plan_watch, record_watch,
};
use std::sync::Arc;

#[pyclass(name = "_WatchContract", frozen, module = "roomkit_tools._native")]
pub(super) struct PythonWatchContract;

fn malformed(_: serde_json::Error) -> PyErr {
    InvalidInputError::new_err("Invalid watch request or snapshot")
}

#[pymethods]
impl PythonWatchContract {
    #[staticmethod]
    fn definition_json() -> PyResult<String> {
        serde_json::to_string(&WatchTool::definition()).map_err(malformed)
    }
    #[staticmethod]
    fn plan(backend: &str, arguments: &str, rows: &str) -> PyResult<String> {
        let input = serde_json::from_str(arguments).map_err(malformed)?;
        let entries = serde_json::from_str(rows).map_err(malformed)?;
        Ok(plan_watch(backend, input, entries)
            .map_err(|e| tool_error(&e))?
            .text)
    }
    #[staticmethod]
    fn commit(backend: &str, change: &str, watch_id: &str) -> PyResult<String> {
        let result = serde_json::from_str(change).map_err(malformed)?;
        let saved = commit_watch(backend, &result, watch_id).map_err(|e| tool_error(&e))?;
        serde_json::to_string(&saved).map_err(malformed)
    }
    #[staticmethod]
    fn due(backend: &str, watch: &str) -> PyResult<bool> {
        checkable(&serde_json::from_str(watch).map_err(malformed)?, backend)
            .map_err(|e| tool_error(&e))
    }
    #[staticmethod]
    fn record(backend: &str, watch: &str, value: Option<f64>, failed: bool) -> PyResult<String> {
        let current = serde_json::from_str(watch).map_err(malformed)?;
        let result = record_watch(backend, current, value, failed).map_err(|e| tool_error(&e))?;
        serde_json::to_string(&result).map_err(malformed)
    }
}

#[pyclass(name = "_TwelveDataWatch", frozen, module = "roomkit_tools._native")]
pub(super) struct PythonTwelveDataWatch(Arc<TwelveDataWatch>);

#[pymethods]
impl PythonTwelveDataWatch {
    #[new]
    fn new(api_key: &str) -> PyResult<Self> {
        let backend = TwelveDataWatch::new(api_key).map_err(|e| tool_error(&e))?;
        Ok(Self(Arc::new(backend)))
    }

    fn name(&self) -> &str {
        self.0.name()
    }

    fn read<'py>(
        &self,
        py: Python<'py>,
        resource: String,
        measure: String,
        reading_unit: String,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let backend = Arc::clone(&self.0);
        let token = cancellation.token.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            backend
                .read(&resource, &measure, &reading_unit, &token)
                .await
                .map_err(|e| tool_error(&e))
        })
    }
}
