//! Mutation bindings share the existing Rust workspace and commit boundary.

use std::path::PathBuf;
use std::sync::Arc;

use pyo3::prelude::*;
use roomkit_tools_fs::{
    CopyInput, CopyLimits, CopyTool, EditInput, EditLimits, EditTool, MakeDirectoryInput,
    MakeDirectoryTool, MoveInput, MoveLimits, MoveTool, PatchInput, PatchLimits, PatchTool,
    TrashInput, TrashTool, Workspace, WriteInput, WriteLimits, WriteTool,
};
use serde::Deserialize;
use tokio::sync::OnceCell;

use super::{Cancellation, InvalidInputError, ToolError, tool_error};

host_options!(WriteOptions, WriteLimits, max_file_bytes);
host_options!(EditOptions, EditLimits, max_file_bytes);

host_options!(MoveOptions, MoveLimits, max_entries, max_total_bytes);
host_options!(CopyOptions, CopyLimits, max_entries, max_total_bytes);

/// The options of a tool that takes no host bound: none is accepted.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoOptions {}

host_options!(
    PatchOptions,
    PatchLimits,
    max_changes,
    max_input_bytes,
    max_file_bytes,
    max_lines,
    max_comparison_cells,
    max_output_bytes,
    max_context_lines,
);

/// Lazily resolved host scope shared across tool instances and Python loops.
#[pyclass(name = "_Workspace", frozen, module = "roomkit_tools._native")]
#[derive(Clone, Debug)]
pub(super) struct PythonWorkspace {
    root: PathBuf,
    roots: Vec<(PathBuf, PathBuf)>,
    excluded: Vec<PathBuf>,
    resolved: Arc<OnceCell<Workspace>>,
}

#[pymethods]
impl PythonWorkspace {
    #[new]
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            roots: Vec::new(),
            excluded: Vec::new(),
            resolved: Arc::new(OnceCell::new()),
        }
    }

    fn scoped(&self, roots: Vec<(PathBuf, PathBuf)>, excluded: Vec<PathBuf>) -> Self {
        Self {
            roots,
            excluded,
            ..self.clone()
        }
    }
}

impl PythonWorkspace {
    async fn resolve(&self) -> Result<Workspace, roomkit_tools_core::ToolError> {
        // Unlike independent lazy read tools, concurrent mutation constructors
        // must resolve to the same lock. Cancelled/failed initialization can be
        // retried; no Python task or lock is bound to a particular asyncio loop.
        self.resolved
            .get_or_try_init(|| Workspace::new(&self.root))
            .await
            .map(|workspace| workspace.scoped(&self.roots, &self.excluded))
    }
}

// `configure` applies the host options to the tool built on the workspace.
macro_rules! mutation_binding {
    ($binding:ident, $name:literal, $tool:ty, $options:ty, $input:ty, $operation:ident, $configure:expr
        $(, review = $preview:ident)? $(, source = $source:ident)?
    ) => {
        #[pyclass(name = $name, frozen, module = "roomkit_tools._native")]
        #[derive(Clone, Debug)]
        pub(super) struct $binding {
            tool: $tool,
        }

        #[pymethods]
        impl $binding {
            #[staticmethod]
            #[pyo3(signature = (workspace, options_json, cancellation $(, $source = None)?))]
            fn create<'py>(
                py: Python<'py>,
                workspace: &PythonWorkspace,
                options_json: String,
                cancellation: &Cancellation,
                $($source: Option<&PythonWorkspace>,)?
            ) -> PyResult<Bound<'py, PyAny>> {
                let workspace = workspace.clone();
                $(let $source = $source.cloned();)?
                let token = cancellation.token.clone();
                let guard = token.clone().drop_guard();
                crate::runtime::future_into_py(py, async move {
                    let _guard = guard;
                    let options: $options = serde_json::from_str(&options_json)
                        .map_err(|error| InvalidInputError::new_err(error.to_string()))?;
                    if token.is_cancelled() {
                        return Err(tool_error(&roomkit_tools_core::ToolError::Cancelled));
                    }
                    let workspace = workspace
                        .resolve()
                        .await
                        .map_err(|error| tool_error(&error))?;
                    let configure: fn(
                        $tool,
                        $options,
                    ) -> Result<$tool, roomkit_tools_core::ToolError> = $configure;
                    let tool = configure(<$tool>::from_workspace(workspace), options)
                        .map_err(|error| tool_error(&error))?;
                    $(
                        let tool = if let Some(source) = $source {
                            let readable = source.resolve().await.map_err(|error| tool_error(&error))?;
                            tool.with_source_workspace(&readable)
                        } else {
                            tool
                        };
                    )?
                    if token.is_cancelled() {
                        return Err(tool_error(&roomkit_tools_core::ToolError::Cancelled));
                    }
                    Ok(Self { tool })
                })
            }

            #[staticmethod]
            fn definition_json() -> PyResult<String> {
                serde_json::to_string(&<$tool>::definition())
                    .map_err(|_| ToolError::new_err("Unable to serialize the tool definition"))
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
                    let input: $input = serde_json::from_str(&arguments_json)
                        .map_err(|error| InvalidInputError::new_err(error.to_string()))?;
                    // The Rust worker keeps the workspace lock even if Python
                    // drops this future. A commit already started may finish.
                    let output = tool
                        .$operation(input, &token)
                        .await
                        .map_err(|error| tool_error(&error))?;
                    serde_json::to_string(&output)
                        .map_err(|_| ToolError::new_err("Unable to serialize the tool result"))
                })
            }

            $(
                fn $preview<'py>(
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
                        let input: $input = serde_json::from_str(&arguments_json)
                            .map_err(|error| InvalidInputError::new_err(error.to_string()))?;
                        let result = tool.$preview(input, &token)
                            .await
                            .map_err(|error| tool_error(&error))?;
                        Ok((result.expected_revision, result.text, result.clipped))
                    })
                }
            )?
        }
    };
}

mutation_binding!(
    PythonWriteTool,
    "_WriteTool",
    WriteTool,
    WriteOptions,
    WriteInput,
    write,
    |tool, options| tool.with_limits(options.limits()),
    review = preview
);
mutation_binding!(
    PythonEditTool,
    "_EditTool",
    EditTool,
    EditOptions,
    EditInput,
    edit,
    |tool, options| tool.with_limits(options.limits()),
    review = preview
);
mutation_binding!(
    PythonPatchTool,
    "_PatchTool",
    PatchTool,
    PatchOptions,
    PatchInput,
    patch,
    |tool, options| tool.with_limits(options.limits())
);
mutation_binding!(
    PythonMoveTool,
    "_MoveTool",
    MoveTool,
    MoveOptions,
    MoveInput,
    r#move,
    |tool, options| tool.with_limits(options.limits())
);
mutation_binding!(
    PythonCopyTool,
    "_CopyTool",
    CopyTool,
    CopyOptions,
    CopyInput,
    copy,
    |tool, options| tool.with_limits(options.limits()),
    source = source_workspace
);
mutation_binding!(
    PythonMakeDirectoryTool,
    "_MakeDirectoryTool",
    MakeDirectoryTool,
    NoOptions,
    MakeDirectoryInput,
    make_directory,
    |tool, NoOptions {}| Ok(tool)
);
mutation_binding!(
    PythonTrashTool,
    "_TrashTool",
    TrashTool,
    NoOptions,
    TrashInput,
    trash,
    |tool, NoOptions {}| Ok(tool)
);
