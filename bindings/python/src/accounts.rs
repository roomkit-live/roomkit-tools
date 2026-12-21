//! I/O in macOS or on the host event loop. Contracts and transitions stay native.
use super::{Cancellation, InvalidInputError, ToolError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_accounts::{AppleMail, GraphCall};
use serde_json::Value;

fn decode(json: &str) -> PyResult<Value> {
    serde_json::from_str(json).map_err(|_| InvalidInputError::new_err("Invalid account data"))
}

fn encode(value: &impl serde::Serialize) -> PyResult<String> {
    serde_json::to_string(value).map_err(|_| ToolError::new_err("Cannot serialize account data"))
}

#[pyclass(name = "_AppleMail", frozen, module = "roomkit_tools._native")]
pub(super) struct PythonAppleMail(AppleMail);

#[pymethods]
impl PythonAppleMail {
    #[new]
    fn new() -> Self {
        Self(AppleMail::new())
    }
    fn is_available(&self) -> bool {
        self.0.is_available()
    }
    fn definitions(&self) -> PyResult<String> {
        encode(&self.0.definitions())
    }
    #[pyo3(signature=(name, arguments, cancellation))]
    fn call<'py>(
        &self,
        py: Python<'py>,
        name: Option<String>,
        arguments: &str,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let args = decode(arguments)?;
        let session = self.0.clone();
        let token = cancellation.token.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            if let Some(name) = name {
                encode(
                    &session
                        .call(&name, args, &token)
                        .await
                        .map_err(|e| tool_error(&e))?,
                )
            } else {
                session.probe(&token).await.map_err(|e| tool_error(&e))?;
                Ok("{}".to_owned())
            }
        })
    }
}

#[pyclass(name = "_GraphCall", module = "roomkit_tools._native")]
pub(super) struct PythonGraphCall(GraphCall);

#[pymethods]
impl PythonGraphCall {
    #[new]
    #[pyo3(signature=(service, write, name, arguments))]
    fn new(service: &str, write: bool, name: Option<&str>, arguments: &str) -> PyResult<Self> {
        GraphCall::new(service, write, name, decode(arguments)?)
            .map(Self)
            .map_err(|e| tool_error(&e))
    }
    #[staticmethod]
    fn definitions(service: &str, write: bool) -> PyResult<String> {
        encode(&GraphCall::definitions(service, write).map_err(|e| tool_error(&e))?)
    }

    #[staticmethod]
    fn changes_state(service: &str, write: bool, name: &str) -> bool {
        GraphCall::changes_state(service, write, name)
    }

    fn advance(&mut self, answer: &str) -> PyResult<(&'static str, String)> {
        let (kind, data) = self
            .0
            .advance(&decode(answer)?)
            .map_err(|e| tool_error(&e))?;
        if kind == "done" {
            return Ok((
                kind,
                encode(&GraphCall::render(data).map_err(|e| tool_error(&e))?)?,
            ));
        }
        Ok((kind, encode(&data)?))
    }
}
