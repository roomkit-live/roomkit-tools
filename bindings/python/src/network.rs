//! Python bindings for the host's own local network and the network tools.
use pyo3::prelude::*;
use roomkit_tools_network::{
    LocalNetwork, NetworkBackend, NetworkCheckTool, NetworkDevicesTool, NetworkLimits,
};
use std::sync::Arc;

use super::{Cancellation, InvalidInputError, ToolError, tool_error};

#[pyclass(name = "_LocalNetwork", frozen, module = "roomkit_tools._native")]
#[derive(Clone, Debug)]
pub(super) struct PythonLocalNetwork {
    backend: Arc<LocalNetwork>,
}

#[pymethods]
impl PythonLocalNetwork {
    #[new]
    #[pyo3(signature = (options_json, probe_devices=false))]
    fn new(options_json: &str, probe_devices: bool) -> PyResult<Self> {
        let limits: NetworkLimits = serde_json::from_str(options_json)
            .map_err(|e| InvalidInputError::new_err(e.to_string()))?;
        let network = LocalNetwork::new()
            .with_limits(limits)
            .map_err(|e| tool_error(&e))?
            .with_probe_devices(probe_devices);
        Ok(Self {
            backend: Arc::new(network),
        })
    }

    fn is_available(&self) -> bool {
        self.backend.is_available()
    }

    fn supports(&self, tool: &str) -> bool {
        self.backend.supports(tool)
    }

    #[staticmethod]
    fn definition_json(name: &str) -> PyResult<String> {
        let definition = match name {
            "network_devices" => NetworkDevicesTool::definition(),
            "network_check" => NetworkCheckTool::definition(),
            _ => return Err(InvalidInputError::new_err("unknown network tool")),
        };
        serde_json::to_string(&definition).map_err(|e| ToolError::new_err(e.to_string()))
    }

    fn call<'py>(
        &self,
        py: Python<'py>,
        name: String,
        arguments_json: String,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let token = cancellation.token.clone();
        let backend: Arc<dyn NetworkBackend> = self.backend.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            macro_rules! serve {
                ($tool:ident) => {{
                    let input = serde_json::from_str(&arguments_json)
                        .map_err(|e| InvalidInputError::new_err(e.to_string()))?;
                    let result = $tool::new(backend)
                        .call(input, &token)
                        .await
                        .map_err(|e| tool_error(&e))?;
                    serde_json::to_string(&result)
                }};
            }
            match name.as_str() {
                "network_devices" => serve!(NetworkDevicesTool),
                "network_check" => serve!(NetworkCheckTool),
                _ => return Err(InvalidInputError::new_err("unknown network tool")),
            }
            .map_err(|e| ToolError::new_err(e.to_string()))
        })
    }
}
