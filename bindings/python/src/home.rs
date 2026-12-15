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

use roomkit_tools_home::{
    ControlHomeDeviceInput, HomeControlTool, control_input, control_observation, control_plan,
    control_request, render_control,
};

fn command(arguments: &str) -> PyResult<ControlHomeDeviceInput> {
    let input = serde_json::from_str(arguments)
        .map_err(|_| InvalidInputError::new_err("Invalid home command"))?;
    control_input(input).map_err(|e| tool_error(&e))
}

#[pyclass(
    name = "_HomeControlContract",
    frozen,
    module = "roomkit_tools._native"
)]
pub(super) struct PythonHomeControlContract;

#[pymethods]
impl PythonHomeControlContract {
    #[staticmethod]
    fn definition_json() -> PyResult<String> {
        serde_json::to_string(&HomeControlTool::definition()).map_err(malformed)
    }
    #[staticmethod]
    fn resolve(arguments: &str) -> PyResult<String> {
        serde_json::to_string(&command(arguments)?).map_err(malformed)
    }
    #[staticmethod]
    fn render(provider: &str, change: &str) -> PyResult<String> {
        let data = serde_json::from_str(change).map_err(malformed)?;
        let output = render_control(provider, data).map_err(|e| tool_error(&e))?;
        serde_json::to_string(&output).map_err(malformed)
    }
    #[staticmethod]
    fn request(arguments: &str) -> PyResult<String> {
        Ok(control_request(&command(arguments)?)
            .map_err(|e| tool_error(&e))?
            .to_string())
    }
    #[staticmethod]
    fn plan(arguments: &str, before: &str) -> PyResult<String> {
        Ok(control_plan(&command(arguments)?, before)
            .map_err(|e| tool_error(&e))?
            .to_string())
    }
    #[staticmethod]
    fn observe(arguments: &str, plan: &str, after: &str) -> PyResult<String> {
        let plan = serde_json::from_str(plan).map_err(malformed)?;
        let change =
            control_observation(&command(arguments)?, &plan, after).map_err(|e| tool_error(&e))?;
        serde_json::to_string(&change).map_err(malformed)
    }
}
