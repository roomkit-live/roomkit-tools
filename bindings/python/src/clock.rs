//! Bind the Python host's clock snapshot to the same three native tools.
use super::{Cancellation, InvalidInputError, ToolError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_clock::{
    ClockBackend, ConvertTimeTool, CurrentTimeTool, DateInfoTool, SystemClock,
};
use std::sync::Arc;

#[derive(Debug)]
struct Snapshot {
    timestamp: i64,
    timezone: Option<String>,
}

impl ClockBackend for Snapshot {
    fn unix_timestamp(&self) -> i64 {
        self.timestamp
    }
    fn timezone(&self) -> Option<String> {
        self.timezone.clone()
    }
}

#[pyclass(name = "_ClockContract", frozen, module = "roomkit_tools._native")]
pub(super) struct PythonClockContract;

fn invalid() -> PyErr {
    InvalidInputError::new_err(
        "Invalid clock request. Check the date, time and time zone arguments.",
    )
}

#[pymethods]
impl PythonClockContract {
    #[staticmethod]
    fn unix_timestamp() -> i64 {
        SystemClock::new().unix_timestamp()
    }
    #[staticmethod]
    fn timezone() -> Option<String> {
        SystemClock::new().timezone()
    }
    #[staticmethod]
    fn definition_json(name: &str) -> PyResult<String> {
        let def = match name {
            "get_current_time" => CurrentTimeTool::definition(),
            "get_date_info" => DateInfoTool::definition(),
            "convert_time" => ConvertTimeTool::definition(),
            _ => return Err(invalid()),
        };
        serde_json::to_string(&def).map_err(|_| invalid())
    }

    #[staticmethod]
    #[pyo3(signature=(name,arguments,timestamp,timezone,cancellation))]
    fn call<'py>(
        py: Python<'py>,
        name: String,
        arguments: String,
        timestamp: i64,
        timezone: Option<String>,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let token = cancellation.token.clone();
        let guard = token.clone().drop_guard();
        let backend = Arc::new(Snapshot {
            timestamp,
            timezone,
        });
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            macro_rules! run {
                ($tool:ident,$method:ident) => {{
                    let input = serde_json::from_str(&arguments).map_err(|_| invalid())?;
                    let output = $tool::new(backend)
                        .$method(input, &token)
                        .await
                        .map_err(|e| tool_error(&e))?;
                    serde_json::to_string(&output)
                }};
            }
            match name.as_str() {
                "get_current_time" => run!(CurrentTimeTool, get_current_time),
                "get_date_info" => run!(DateInfoTool, get_date_info),
                "convert_time" => run!(ConvertTimeTool, convert_time),
                _ => return Err(invalid()),
            }
            .map_err(|_| ToolError::new_err("Could not serialize clock result"))
        })
    }
}
