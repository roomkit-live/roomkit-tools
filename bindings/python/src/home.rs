//! Share the home tool contract and Hubitat projection with Python.
use super::{InvalidInputError, UnsupportedResourceError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_home::{
    GetHomeStatusInput, HomeStatusTool, home_query, hubitat_request, parse_hubitat, render_home,
};

#[pyclass(name = "_HomeContract", frozen, module = "roomkit_tools._native")]
pub(super) struct PythonHomeContract;

fn malformed(_: serde_json::Error) -> PyErr {
    UnsupportedResourceError::new_err("Invalid home state response")
}

fn query(arguments: &str) -> PyResult<GetHomeStatusInput> {
    let input = serde_json::from_str(arguments)
        .map_err(|_| InvalidInputError::new_err("Invalid home filters"))?;
    home_query(input).map_err(|e| tool_error(&e))
}

#[pymethods]
impl PythonHomeContract {
    #[staticmethod]
    fn definition_json() -> PyResult<String> {
        serde_json::to_string(&HomeStatusTool::definition()).map_err(malformed)
    }
    #[staticmethod]
    fn resolve(arguments: &str) -> PyResult<String> {
        serde_json::to_string(&query(arguments)?).map_err(malformed)
    }
    #[staticmethod]
    fn render(provider: &str, snapshot: &str) -> PyResult<String> {
        let data = serde_json::from_str(snapshot).map_err(malformed)?;
        let output = render_home(provider, data).map_err(|e| tool_error(&e))?;
        serde_json::to_string(&output).map_err(malformed)
    }
    #[staticmethod]
    fn hubitat_request(arguments: &str) -> PyResult<String> {
        Ok(hubitat_request(&query(arguments)?).to_string())
    }
    #[staticmethod]
    fn parse_hubitat(arguments: &str, raw: &str) -> PyResult<String> {
        let snapshot = parse_hubitat(&query(arguments)?, raw).map_err(|e| tool_error(&e))?;
        serde_json::to_string(&snapshot).map_err(malformed)
    }
}
