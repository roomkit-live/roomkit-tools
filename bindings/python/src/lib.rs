//! Optional `CPython` bindings; tool behavior stays in the Rust tool crates.

use std::path::PathBuf;

use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use roomkit_tools_code::{CodeOutlineInput, CodeOutlineLimits, CodeOutlineTool};
use roomkit_tools_fs::{
    DiffInput, DiffLimits, DiffTool, GlobInput, GlobLimits, GlobTool, GrepInput, GrepLimits,
    GrepTool, ListInput, ListLimits, ListTool, ReadInput, ReadLimits, ReadTool,
};
use roomkit_tools_image::{ViewImageInput, ViewImageLimits, ViewImageTool};
use roomkit_tools_process::ShellLimits;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

mod agents;
mod computer;
mod desktop;
mod display;
mod docs;
mod ends;
mod events;
#[cfg(target_os = "macos")]
mod foreground;
mod fork;
mod memory;
mod network;
mod ocr;
mod pdf;
mod plans;
mod telephony;

pyo3::create_exception!(roomkit_tools, ToolError, PyException, "Base tool failure.");
pyo3::create_exception!(
    roomkit_tools,
    InvalidInputError,
    ToolError,
    "Invalid tool input."
);
pyo3::create_exception!(
    roomkit_tools,
    AccessRefusedError,
    ToolError,
    "Access was refused."
);
pyo3::create_exception!(
    roomkit_tools,
    LimitExceededError,
    ToolError,
    "A host limit was exceeded."
);
pyo3::create_exception!(
    roomkit_tools,
    UnsupportedResourceError,
    ToolError,
    "Unsupported resource."
);
pyo3::create_exception!(
    roomkit_tools,
    ToolIOError,
    ToolError,
    "An I/O operation failed."
);
pyo3::create_exception!(
    roomkit_tools,
    ForkedProcessError,
    ToolError,
    "Native tools are unusable in a process forked after its parent's first native call."
);
pyo3::import_exception!(asyncio, CancelledError);

fn tool_error(error: &roomkit_tools_core::ToolError) -> PyErr {
    let message = error.to_string();
    match error {
        roomkit_tools_core::ToolError::InvalidInput(_) => InvalidInputError::new_err(message),
        roomkit_tools_core::ToolError::AccessRefused(_) => AccessRefusedError::new_err(message),
        roomkit_tools_core::ToolError::LimitExceeded(_) => LimitExceededError::new_err(message),
        roomkit_tools_core::ToolError::UnsupportedResource(_) => {
            UnsupportedResourceError::new_err(message)
        }
        roomkit_tools_core::ToolError::Cancelled => CancelledError::new_err(message),
        roomkit_tools_core::ToolError::Io { source, .. } => {
            // Hosts can distinguish a denied operation from an unreachable
            // network without putting OS text or paths into model-facing errors.
            let exception = ToolIOError::new_err(message);
            if let Some(code) = source.raw_os_error() {
                let _ = Python::try_attach(|py| exception.value(py).setattr("errno", code));
            }
            exception
        }
        _ => ToolError::new_err(message),
    }
}

// Only supplied host bounds override Rust defaults. Validation remains in each
// tool's with_limits method; model input schemas still come from its input type.
macro_rules! host_options {
    ($options:ident, $limits:ty, $($field:ident),+ $(,)?) => {
        #[derive(Default, Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(clippy::struct_field_names, reason = "preserve public Rust limit names, also for single-field options")]
        struct $options {
            $($field: Option<usize>,)+
        }

        impl $options {
            fn limits(self) -> $limits {
                let mut limits = <$limits>::default();
                $(if let Some(value) = self.$field {
                    limits.$field = value;
                })+
                limits
            }
        }
    };
}

host_options!(
    ViewImageOptions,
    ViewImageLimits,
    max_file_bytes,
    max_dimension,
    max_pixels,
    max_decode_bytes,
    max_edge,
    max_image_bytes,
    default_timeout_ms,
    max_timeout_ms
);
host_options!(
    CodeOutlineOptions,
    CodeOutlineLimits,
    max_file_bytes,
    max_output_bytes,
    max_symbols,
    max_scan_symbols,
    max_scan_nodes,
    max_depth,
    max_signature_bytes,
    default_timeout_ms,
    max_timeout_ms
);
host_options!(
    ReadOptions,
    ReadLimits,
    max_file_bytes,
    max_output_bytes,
    max_lines
);
host_options!(
    ListOptions,
    ListLimits,
    max_entries,
    max_output_bytes,
    max_scan_entries
);
host_options!(
    GlobOptions,
    GlobLimits,
    max_matches,
    max_output_bytes,
    max_scan_entries,
    max_depth
);
host_options!(
    GrepOptions,
    GrepLimits,
    max_matches,
    max_output_bytes,
    max_scan_entries,
    max_depth,
    max_file_bytes,
    max_total_bytes,
    max_context_lines,
    max_line_bytes
);

host_options!(
    DiffOptions,
    DiffLimits,
    max_file_bytes,
    max_lines,
    max_comparison_cells,
    max_output_bytes,
    max_context_lines
);

mod accounts;
mod agenda;
mod automations;
mod checklist;
mod clock;
mod home;
mod maps;
mod mutation;
mod output;
mod process;
mod recipe;
mod runtime;
mod search;
mod secrets;
mod ui;
mod watches;
mod weather;
mod web;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ShellOptions {
    max_command_bytes: Option<usize>,
    max_output_bytes: Option<usize>,
    default_timeout_ms: Option<u64>,
    max_timeout_ms: Option<u64>,
    keep_background_jobs: Option<bool>,
    background_on_timeout: Option<bool>,
    inherit_env: Option<Vec<String>>,
    env: Option<std::collections::BTreeMap<String, String>>,
}

impl ShellOptions {
    fn limits(self) -> ShellLimits {
        let mut limits = ShellLimits::default();
        if let Some(value) = self.max_command_bytes {
            limits.max_command_bytes = value;
        }
        if let Some(value) = self.max_output_bytes {
            limits.max_output_bytes = value;
        }
        if let Some(value) = self.default_timeout_ms {
            limits.default_timeout_ms = value;
        }
        if let Some(value) = self.max_timeout_ms {
            limits.max_timeout_ms = value;
        }
        if let Some(value) = self.keep_background_jobs {
            limits.keep_background_jobs = value;
        }
        if let Some(value) = self.background_on_timeout {
            limits.background_on_timeout = value;
        }
        limits
    }
}

#[pyclass(name = "_Cancellation", frozen, module = "roomkit_tools._native")]
#[derive(Clone, Debug)]
struct Cancellation {
    token: CancellationToken,
}

impl Default for Cancellation {
    fn default() -> Self {
        Self {
            token: runtime::cancellation_token(),
        }
    }
}

#[pymethods]
impl Cancellation {
    #[new]
    fn new() -> PyResult<Self> {
        // Every wrapper creates a token first: a forked child fails here.
        fork::ensure_unforked()?;
        Ok(Self::default())
    }

    fn cancel(&self) {
        self.token.cancel();
    }

    fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }
}

// Root-configured bindings own one tool and one cancellation token per call.
// Execution and cleanup remain in Rust; there is no global tool registry.
macro_rules! rooted_binding {
    ($binding:ident, $name:literal, $tool:ty, $options:ty, $input:ty, $method:ident, $operation:ident $(, $scoped:ident)?) => {
        #[pyclass(name = $name, frozen, module = "roomkit_tools._native")]
        #[derive(Clone, Debug)]
        struct $binding {
            tool: $tool,
        }

        #[pymethods]
        impl $binding {
            $(fn $scoped(&self, roots: Vec<(PathBuf, PathBuf)>, excluded: Vec<PathBuf>) -> Self {
                Self {tool: self.tool.scoped(&roots, &excluded)}
            })?

            #[staticmethod]
            fn create<'py>(
                py: Python<'py>,
                root: PathBuf,
                options_json: String,
                cancellation: &Cancellation,
            ) -> PyResult<Bound<'py, PyAny>> {
                let token = cancellation.token.clone();
                let guard = token.clone().drop_guard();
                crate::runtime::future_into_py(py, async move {
                    let _guard = guard;
                    let options: $options = serde_json::from_str(&options_json)
                        .map_err(|error| InvalidInputError::new_err(error.to_string()))?;
                    // Root resolution is async; dropping the bridge future
                    // cancels it. Construction does not execute a tool call.
                    if token.is_cancelled() {
                        return Err(tool_error(&roomkit_tools_core::ToolError::Cancelled));
                    }
                    let tool = <$tool>::new(root)
                        .await
                        .and_then(|tool| tool.with_limits(options.limits()))
                        .map_err(|error| tool_error(&error))?;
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

            fn $method<'py>(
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
                    let output = tool
                        .$operation(input, &token)
                        .await
                        .map_err(|error| tool_error(&error))?;
                    serde_json::to_string(&output)
                        .map_err(|_| ToolError::new_err("Unable to serialize the tool result"))
                })
            }
        }
    };
}

rooted_binding!(
    PythonViewImageTool,
    "_ViewImageTool",
    ViewImageTool,
    ViewImageOptions,
    ViewImageInput,
    call,
    view,
    scoped
);
rooted_binding!(
    PythonCodeOutlineTool,
    "_CodeOutlineTool",
    CodeOutlineTool,
    CodeOutlineOptions,
    CodeOutlineInput,
    call,
    outline,
    scoped
);
rooted_binding!(
    PythonReadTool,
    "_ReadTool",
    ReadTool,
    ReadOptions,
    ReadInput,
    read,
    read,
    scoped
);
rooted_binding!(
    PythonListTool,
    "_ListTool",
    ListTool,
    ListOptions,
    ListInput,
    call,
    list,
    scoped
);
rooted_binding!(
    PythonGlobTool,
    "_GlobTool",
    GlobTool,
    GlobOptions,
    GlobInput,
    call,
    glob,
    scoped
);
rooted_binding!(
    PythonGrepTool,
    "_GrepTool",
    GrepTool,
    GrepOptions,
    GrepInput,
    call,
    grep,
    scoped
);

rooted_binding!(
    PythonDiffTool,
    "_DiffTool",
    DiffTool,
    DiffOptions,
    DiffInput,
    call,
    diff,
    scoped
);

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    #[cfg(target_os = "macos")]
    foreground::register(module)?;
    module.add_class::<computer::PythonComputerDriver>()?;
    module.add_class::<computer::PythonMouse>()?;
    module.add_class::<display::Screen>()?;
    module.add_class::<display::Cursor>()?;
    module.add_class::<display::Views>()?;
    module.add_class::<display::Sequence>()?;
    module.add_class::<desktop::PythonLocalDesktop>()?;
    module.add_class::<network::PythonLocalNetwork>()?;
    module.add_class::<events::PythonSchedule>()?;
    module.add_class::<events::EventStream>()?;
    module.add_class::<telephony::PythonTelephonyRequest>()?;
    module.add_class::<agents::PythonAgentContract>()?;
    module.add_class::<docs::PythonDocsContract>()?;
    module.add_class::<docs::PythonFileDocs>()?;
    module.add_class::<memory::Contract>()?;
    module.add_class::<memory::Files>()?;
    module.add_class::<plans::PythonPlanContract>()?;
    module.add_class::<plans::PythonMemoryPlanBackend>()?;
    runtime::install(module)?;
    module.add_function(wrap_pyfunction!(ocr::ocr_definition_json, module)?)?;
    module.add_class::<ocr::PythonLlamaOcr>()?;
    module.add_class::<ocr::PythonRustoOcr>()?;
    module.add_class::<ocr::PythonOcrTool>()?;
    module.add_class::<ocr::PythonOcrPage>()?;
    module.add_class::<pdf::PythonPdfReadTool>()?;
    module.add_class::<pdf::PythonPdfReading>()?;
    module.add_class::<Cancellation>()?;
    module.add_class::<PythonCodeOutlineTool>()?;
    module.add_class::<PythonViewImageTool>()?;
    module.add_class::<accounts::PythonAppleMail>()?;
    module.add_class::<accounts::PythonGraphCall>()?;
    module.add_class::<agenda::PythonAgendaContract>()?;
    module.add_class::<clock::PythonClockContract>()?;
    module.add_class::<home::PythonHomeControlContract>()?;
    module.add_class::<home::PythonHomeContract>()?;
    module.add_class::<secrets::PythonSecretVault>()?;
    module.add_class::<secrets::PythonSecretStore>()?;
    module.add_class::<recipe::PythonRecipeContract>()?;
    module.add_class::<checklist::PythonChecklistTool>()?;
    module.add_class::<ui::PythonUiSession>()?;
    module.add_class::<automations::PythonAutomationContract>()?;
    module.add_class::<watches::PythonWatchContract>()?;
    module.add_class::<watches::PythonTwelveDataWatch>()?;
    module.add_class::<maps::PythonRouteBackend>()?;
    module.add_class::<weather::PythonWeatherBackend>()?;
    module.add_class::<maps::PythonRouteTool>()?;
    module.add_class::<weather::PythonWeatherTool>()?;
    module.add_class::<web::PythonWebFetchTool>()?;
    module.add_class::<search::PythonSearchBackend>()?;
    module.add_class::<search::PythonWebSearchTool>()?;
    module.add_class::<PythonReadTool>()?;
    module.add_class::<PythonListTool>()?;
    module.add_class::<PythonGlobTool>()?;
    module.add_class::<PythonGrepTool>()?;
    module.add_class::<PythonDiffTool>()?;
    module.add_class::<output::PythonShellTool>()?;
    module.add_class::<ends::PythonJobEnds>()?;
    module.add_function(wrap_pyfunction!(ends::contract_types_json, module)?)?;
    module.add_class::<output::PythonOutputStore>()?;
    module.add_class::<process::PythonProcessSession>()?;
    process::install(module)?;
    module.add_class::<mutation::PythonWorkspace>()?;
    module.add_class::<mutation::PythonWriteTool>()?;
    module.add_class::<mutation::PythonEditTool>()?;
    module.add_class::<mutation::PythonPatchTool>()?;
    module.add_class::<mutation::PythonMoveTool>()?;
    module.add_class::<mutation::PythonCopyTool>()?;
    module.add_class::<mutation::PythonMakeDirectoryTool>()?;
    module.add_class::<mutation::PythonTrashTool>()?;
    let py = module.py();
    module.add("ToolError", py.get_type::<ToolError>())?;
    module.add("InvalidInputError", py.get_type::<InvalidInputError>())?;
    module.add("AccessRefusedError", py.get_type::<AccessRefusedError>())?;
    module.add("LimitExceededError", py.get_type::<LimitExceededError>())?;
    module.add(
        "UnsupportedResourceError",
        py.get_type::<UnsupportedResourceError>(),
    )?;
    let io_error = py.get_type::<ToolIOError>();
    io_error.setattr("errno", py.None())?;
    module.add("ToolIOError", io_error)?;
    module.add("ForkedProcessError", py.get_type::<ForkedProcessError>())?;
    Ok(())
}
