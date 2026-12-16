//! The binding supplies snapshots from the Python host's private store.
//! All validation and state transitions live in the standalone crate.
use super::{InvalidInputError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_automations::{AutomationContract, AutomationTool};
use serde::{Serialize, de::DeserializeOwned};

#[pyclass(name = "_AutomationContract", frozen, module = "roomkit_tools._native")]
pub(super) struct PythonAutomationContract;

fn malformed(_: serde_json::Error) -> PyErr {
    InvalidInputError::new_err("Invalid automation request or snapshot")
}

fn decode<T: DeserializeOwned>(text: &str) -> PyResult<T> {
    serde_json::from_str(text).map_err(malformed)
}

fn encode<T: Serialize>(value: &T) -> PyResult<String> {
    serde_json::to_string(value).map_err(malformed)
}

#[pymethods]
impl PythonAutomationContract {
    #[staticmethod]
    fn definition_json() -> PyResult<String> {
        encode(&AutomationTool::definition())
    }

    #[staticmethod]
    fn plan(skills: &str, arguments: &str, rows: &str) -> PyResult<String> {
        Ok(
            AutomationContract::plan(&decode(skills)?, decode(arguments)?, decode(rows)?)
                .map_err(|e| tool_error(&e))?
                .text,
        )
    }

    #[staticmethod]
    fn commit(skills: &str, change: &str, automation_id: &str, before: &str) -> PyResult<String> {
        let row: Option<_> = decode(before)?;
        let next = AutomationContract::commit(
            &decode(skills)?,
            &decode(change)?,
            automation_id,
            row.as_ref(),
        )
        .map_err(|e| tool_error(&e))?;
        encode(&next)
    }

    #[staticmethod]
    fn claim(skills: &str, automation: &str) -> PyResult<String> {
        let running = AutomationContract::claim(&decode(skills)?, &decode(automation)?)
            .map_err(|e| tool_error(&e))?;
        encode(&running)
    }

    #[staticmethod]
    fn finish(running: &str, success: bool, summary: &str) -> PyResult<String> {
        let next = AutomationContract::finish(&decode(running)?, success, summary)
            .map_err(|e| tool_error(&e))?;
        encode(&next)
    }
}
