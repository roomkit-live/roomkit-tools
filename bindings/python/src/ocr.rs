//! The OCR tool and its built-in `RustO` and llama-server recognition backends.
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use super::{Cancellation, CancelledError, InvalidInputError, ToolError, tool_error};
use pyo3::{prelude::*, pybacked::PyBackedBytes};
use roomkit_tools_ocr::{
    DecodedImage, OcrBackend, OcrBlock, OcrIdentity, OcrInput, OcrPage, OcrTool, OcrWorkspace,
};
use roomkit_tools_ocr_llama::LlamaOcr;
use roomkit_tools_ocr_rusto::RustoOcr;

pub(super) fn encode<T: serde::Serialize>(value: &T) -> PyResult<String> {
    serde_json::to_string(value).map_err(|_| ToolError::new_err("Unable to serialize OCR data"))
}
pub(super) fn decode<T: serde::de::DeserializeOwned>(json: &str) -> PyResult<T> {
    serde_json::from_str(json).map_err(|e| InvalidInputError::new_err(e.to_string()))
}

/// The fields of Python's `DecodedImage`, in order.
pub(super) type ImageFields = (&'static str, u32, u32, bool, u32, u32, Cow<'static, [u8]>);

pub(super) fn image_fields(image: DecodedImage) -> ImageFields {
    (
        image.mime.as_str(),
        image.original_width,
        image.original_height,
        image.orientation_applied,
        image.width,
        image.height,
        Cow::Owned(image.pixels),
    )
}

/// What a Python backend answered: its identity and the blocks of an image.
pub(super) fn recognized(
    identity_json: &str,
    blocks_json: &str,
) -> PyResult<(OcrIdentity, Vec<OcrBlock>)> {
    let invalid = |e: serde_json::Error| {
        tool_error(&roomkit_tools_core::ToolError::UnsupportedResource(
            format!("OCR backend returned an invalid identity or blocks: {e}"),
        ))
    };
    Ok((
        serde_json::from_str(identity_json).map_err(invalid)?,
        serde_json::from_str(blocks_json).map_err(invalid)?,
    ))
}

#[pyfunction]
pub(super) fn ocr_definition_json() -> PyResult<String> {
    encode(&OcrTool::definition())
}

/// What a call does around its backend's recognition, which Python awaits.
#[pyclass(name = "_OcrTool", frozen, module = "roomkit_tools._native")]
#[derive(Debug)]
pub(super) struct PythonOcrTool {
    workspace: OcrWorkspace,
}

#[pymethods]
impl PythonOcrTool {
    #[expect(
        clippy::needless_pass_by_value,
        reason = "PyO3 extracts lists as owned vectors"
    )]
    fn scoped(&self, roots: Vec<(PathBuf, PathBuf)>, excluded: Vec<PathBuf>) -> Self {
        Self {
            workspace: self.workspace.scoped(&roots, &excluded),
        }
    }

    #[staticmethod]
    fn create<'py>(
        py: Python<'py>,
        root: String,
        identity_json: &str,
        limits_json: &str,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let identity: OcrIdentity = decode(identity_json)?;
        let limits = decode(limits_json)?;
        let token = cancellation.token.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            let workspace = tokio::select! {
                biased;
                () = token.cancelled() => return Err(CancelledError::new_err("OCR setup cancelled")),
                workspace = OcrWorkspace::new(root, &identity) => workspace,
            };
            let workspace = workspace
                .and_then(|workspace| workspace.with_limits(limits))
                .map_err(|e| tool_error(&e))?;
            Ok(Self { workspace })
        })
    }

    /// Check the arguments and give the call's deadline in seconds.
    fn timeout(&self, arguments_json: &str) -> PyResult<f64> {
        self.workspace
            .timeout(&decode(arguments_json)?)
            .map(|timeout| timeout.as_secs_f64())
            .map_err(|e| tool_error(&e))
    }

    /// The page to complete, and the fields of Python's `DecodedImage`.
    fn load<'py>(
        &self,
        py: Python<'py>,
        arguments_json: &str,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let input: OcrInput = decode(arguments_json)?;
        let workspace = self.workspace.clone();
        let token = cancellation.token.clone();
        crate::runtime::future_into_py(py, async move {
            let (page, image) = tokio::select! {
                biased;
                () = token.cancelled() => return Err(CancelledError::new_err("OCR cancelled")),
                loaded = workspace.load(input) => loaded.map_err(|e| tool_error(&e))?,
            };
            let page = PythonOcrPage {
                page: Mutex::new(Some(page)),
            };
            Ok((page, image_fields(image)))
        })
    }
}

/// An image under recognition: the tool's next call waits for its end.
#[pyclass(name = "_OcrPage", frozen, module = "roomkit_tools._native")]
#[derive(Debug)]
pub(super) struct PythonOcrPage {
    page: Mutex<Option<OcrPage>>,
}

impl PythonOcrPage {
    fn take(&self) -> Option<OcrPage> {
        self.page
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

#[pymethods]
impl PythonOcrPage {
    /// The bounded envelope of what the backend recognized.
    fn output(&self, identity_json: &str, blocks_json: &str) -> PyResult<String> {
        let (identity, blocks) = recognized(identity_json, blocks_json)?;
        let page = self
            .take()
            .ok_or_else(|| ToolError::new_err("OCR page already completed"))?;
        encode(&page.output(identity, blocks).map_err(|e| tool_error(&e))?)
    }

    /// End a call without a result.
    fn close(&self) {
        drop(self.take());
    }
}

/// Python's `DecodedImage`, read from its attributes.
#[derive(FromPyObject)]
pub(super) struct PythonImage {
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

#[pyclass(name = "_LlamaOcr", frozen, module = "roomkit_tools._native")]
#[derive(Debug)]
pub(super) struct PythonLlamaOcr {
    backend: Arc<LlamaOcr>,
}

#[pymethods]
impl PythonLlamaOcr {
    #[new]
    fn new(config_json: &str, api_key: Option<&str>) -> PyResult<Self> {
        let mut backend = LlamaOcr::new(decode(config_json)?).map_err(|e| tool_error(&e))?;
        if let Some(api_key) = api_key {
            backend = backend.with_api_key(api_key).map_err(|e| tool_error(&e))?;
        }
        Ok(Self {
            backend: Arc::new(backend),
        })
    }

    fn identity_json(&self) -> PyResult<String> {
        encode(&self.backend.identity())
    }

    fn recognize<'py>(
        &self,
        py: Python<'py>,
        image: PythonImage,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        recognize(py, image, cancellation, self.backend.clone())
    }
}

#[pyclass(name = "_RustoOcr", frozen, module = "roomkit_tools._native")]
#[derive(Debug)]
pub(super) struct PythonRustoOcr {
    backend: Arc<RustoOcr>,
}

#[pymethods]
impl PythonRustoOcr {
    #[new]
    fn new(config_json: &str) -> PyResult<Self> {
        let backend = RustoOcr::new(decode(config_json)?).map_err(|e| tool_error(&e))?;
        Ok(Self {
            backend: Arc::new(backend),
        })
    }

    fn identity_json(&self) -> PyResult<String> {
        encode(&self.backend.identity())
    }

    fn recognize<'py>(
        &self,
        py: Python<'py>,
        image: PythonImage,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        recognize(py, image, cancellation, self.backend.clone())
    }
}

fn recognize<'py>(
    py: Python<'py>,
    image: PythonImage,
    cancellation: &Cancellation,
    backend: Arc<impl OcrBackend + 'static>,
) -> PyResult<Bound<'py, PyAny>> {
    let image = image.decoded()?;
    let token = cancellation.token.clone();
    crate::runtime::future_into_py(py, async move {
        let blocks = backend.recognize(image, &token).await;
        encode(&blocks.map_err(|e| tool_error(&e))?)
    })
}
