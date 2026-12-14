//! The native checklist owns validation, state and atomic edits.
use super::{Cancellation, InvalidInputError, ToolError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_checklist::{ChecklistTool, ManageChecklistInput};

#[pyclass(name = "_ChecklistTool", frozen, module = "roomkit_tools._native")]
#[derive(Clone, Debug)]
pub(super) struct PythonChecklistTool {
    tool: ChecklistTool,
}

#[pymethods]
impl PythonChecklistTool {
    #[new]
    #[pyo3(signature = (initial=None))]
    fn new(initial: Option<&str>) -> PyResult<Self> {
        let mut tool = ChecklistTool::new();
        if let Some(json) = initial {
            let state = serde_json::from_str(json)
                .map_err(|_| InvalidInputError::new_err("Invalid saved checklist"))?;
            tool = tool.with_initial(state).map_err(|e| tool_error(&e))?;
        }
        Ok(Self { tool })
    }

    #[staticmethod]
    fn definition_json() -> PyResult<String> {
        serde_json::to_string(&ChecklistTool::definition())
            .map_err(|_| ToolError::new_err("Unable to serialize checklist definition"))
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
            let input: ManageChecklistInput =
                serde_json::from_str(&arguments_json).map_err(|_| {
                    InvalidInputError::new_err("Expected action, optional title and labels")
                })?;
            let output = tool
                .manage_checklist(input, &token)
                .await
                .map_err(|e| tool_error(&e))?;
            serde_json::to_string(&output)
                .map_err(|_| ToolError::new_err("Unable to serialize checklist output"))
        })
    }
}
