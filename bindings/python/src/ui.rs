//! Only the asyncio boundary and JSON conversion live here.
use super::{Cancellation, InvalidInputError, ToolError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_ui::UiSession;
use serde::{Serialize, de::DeserializeOwned};

fn decode<T: DeserializeOwned>(json: &str) -> PyResult<T> {
    serde_json::from_str(json).map_err(|_| InvalidInputError::new_err("Invalid UI arguments"))
}

fn encode(value: &impl Serialize) -> PyResult<String> {
    serde_json::to_string(value).map_err(|_| ToolError::new_err("Unable to serialize UI result"))
}

fn unknown() -> PyErr {
    InvalidInputError::new_err("Unknown UI tool")
}

#[pyclass(name = "_UiSession", frozen, module = "roomkit_tools._native")]
#[derive(Clone, Debug)]
pub(super) struct PythonUiSession {
    session: UiSession,
}

#[pymethods]
impl PythonUiSession {
    #[new]
    fn new(surface_id: &str) -> PyResult<Self> {
        Ok(Self {
            session: UiSession::new(surface_id).map_err(|e| tool_error(&e))?,
        })
    }

    #[staticmethod]
    fn definition_json(name: &str) -> PyResult<String> {
        match name {
            "show_ui" => encode(&UiSession::show_ui_definition()),
            "update_ui" => encode(&UiSession::update_ui_definition()),
            "dismiss_ui" => encode(&UiSession::dismiss_ui_definition()),
            _ => Err(unknown()),
        }
    }

    fn call<'py>(
        &self,
        py: Python<'py>,
        name: String,
        arguments: String,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let session = self.session.clone();
        let token = cancellation.token.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            let result = match name.as_str() {
                "show_ui" => session.show_ui(decode(&arguments)?, &token).await,
                "update_ui" => session.update_ui(decode(&arguments)?, &token).await,
                "dismiss_ui" => session.dismiss_ui(decode(&arguments)?, &token).await,
                _ => return Err(unknown()),
            }
            .map_err(|e| tool_error(&e))?;
            encode(&result)
        })
    }

    fn accept_action<'py>(&self, py: Python<'py>, message: String) -> PyResult<Bound<'py, PyAny>> {
        let session = self.session.clone();
        crate::runtime::future_into_py(py, async move {
            let result = session
                .accept_action(decode(&message)?)
                .await
                .map_err(|e| tool_error(&e))?;
            encode(&result)
        })
    }
}
