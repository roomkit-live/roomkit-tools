//! Separate optional native OCR distribution: the RustO recognition backend.
use std::sync::Arc;

use pyo3::{prelude::*, pybacked::PyBackedBytes};
use roomkit_tools_ocr::{DecodedImage, OcrBackend};
use roomkit_tools_ocr_rusto::RustoOcr;
use tokio_util::sync::CancellationToken;

// Reuse the public exception identities from the base package across extensions.
pyo3::import_exception!(roomkit_tools, ToolError);
pyo3::import_exception!(roomkit_tools, InvalidInputError);
pyo3::import_exception!(roomkit_tools, AccessRefusedError);
pyo3::import_exception!(roomkit_tools, LimitExceededError);
pyo3::import_exception!(roomkit_tools, UnsupportedResourceError);
pyo3::import_exception!(roomkit_tools, ToolIOError);
pyo3::import_exception!(roomkit_tools, ForkedProcessError);
pyo3::import_exception!(asyncio, CancelledError);

// Each extension owns its bridge shutdown boundary; no Python callbacks outlive it.
mod runtime;
// Each extension owns its runtime threads, so it also refuses work after fork().
mod fork;

fn error(error: &roomkit_tools_core::ToolError) -> PyErr {
    let message = error.to_string();
    match error {
        roomkit_tools_core::ToolError::InvalidInput(_) => InvalidInputError::new_err(message),
        roomkit_tools_core::ToolError::AccessRefused(_) => AccessRefusedError::new_err(message),
        roomkit_tools_core::ToolError::LimitExceeded(_) => LimitExceededError::new_err(message),
        roomkit_tools_core::ToolError::UnsupportedResource(_) => {
            UnsupportedResourceError::new_err(message)
        }
        roomkit_tools_core::ToolError::Cancelled => CancelledError::new_err(message),
        roomkit_tools_core::ToolError::Io { .. } => ToolIOError::new_err(message),
        _ => ToolError::new_err(message),
    }
}

#[pyclass(frozen, module = "roomkit_tools_ocr_rusto._native")]
#[derive(Clone)]
struct Cancellation {
    token: CancellationToken,
}

#[pymethods]
impl Cancellation {
    #[new]
    fn new() -> PyResult<Self> {
        // Every wrapper creates a token first: a forked child fails here.
        fork::ensure_unforked()?;
        Ok(Self {
            token: runtime::cancellation_token(),
        })
    }
    fn cancel(&self) {
        self.token.cancel();
    }
}

/// The base package's `DecodedImage`, read from its attributes.
/// Kept in sync with bindings/python/src/ocr.rs.
#[derive(FromPyObject)]
struct PythonImage {
    mime: String,
    original_width: u32,
    original_height: u32,
    orientation_applied: bool,
    width: u32,
    height: u32,
    pixels: PyBackedBytes,
}

impl PythonImage {
    fn decoded(self) -> PyResult<DecodedImage> {
        Ok(DecodedImage {
            mime: serde_json::from_value(self.mime.into())
                .map_err(|e| InvalidInputError::new_err(e.to_string()))?,
            original_width: self.original_width,
            original_height: self.original_height,
            orientation_applied: self.orientation_applied,
            width: self.width,
            height: self.height,
            pixels: self.pixels.to_vec(),
        })
    }
}

#[pyclass(name = "RustoOcr", frozen, module = "roomkit_tools_ocr_rusto._native")]
struct Backend {
    backend: Arc<RustoOcr>,
}

#[pymethods]
impl Backend {
    #[new]
    fn new(config_json: &str) -> PyResult<Self> {
        let config = serde_json::from_str(config_json)
            .map_err(|e| InvalidInputError::new_err(e.to_string()))?;
        Ok(Self {
            backend: Arc::new(RustoOcr::new(config).map_err(|e| error(&e))?),
        })
    }

    fn identity_json(&self) -> PyResult<String> {
        serde_json::to_string(&self.backend.identity())
            .map_err(|_| ToolError::new_err("Unable to serialize the OCR identity"))
    }

    fn recognize<'py>(
        &self,
        py: Python<'py>,
        image: PythonImage,
        cancel: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let image = image.decoded()?;
        let backend = Arc::clone(&self.backend);
        let token = cancel.token.clone();
        runtime::future_into_py(py, async move {
            let blocks = backend
                .recognize(image, &token)
                .await
                .map_err(|e| error(&e))?;
            serde_json::to_string(&blocks)
                .map_err(|_| ToolError::new_err("Unable to serialize OCR blocks"))
        })
    }
}

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    runtime::install(module)?;
    module.add_class::<Cancellation>()?;
    module.add_class::<Backend>()?;
    Ok(())
}
