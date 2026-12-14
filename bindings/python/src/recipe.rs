//! Use the Rust recipe transition with the host's synchronous Python store.
use super::{InvalidInputError, ToolError, UnsupportedResourceError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_recipe::{RecipeTool, apply_recipe};

#[pyclass(name = "_RecipeContract", frozen, module = "roomkit_tools._native")]
pub(super) struct PythonRecipeContract;

#[pymethods]
impl PythonRecipeContract {
    #[staticmethod]
    fn definition_json() -> PyResult<String> {
        serde_json::to_string(&RecipeTool::definition())
            .map_err(|_| ToolError::new_err("Could not serialize the recipe definition"))
    }

    #[staticmethod]
    #[pyo3(signature=(arguments,current))]
    fn apply(arguments: &str, current: Option<&str>) -> PyResult<(String, bool)> {
        let input = serde_json::from_str(arguments).map_err(|_| {
            InvalidInputError::new_err("Invalid recipe arguments. Check action and field types.")
        })?;
        let stored = current
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| UnsupportedResourceError::new_err("Invalid stored recipe"))?;
        let (output, write) = apply_recipe(input, stored).map_err(|e| tool_error(&e))?;
        Ok((output.text, write))
    }
}
