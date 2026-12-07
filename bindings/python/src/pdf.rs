//! The PDF tool around a Python OCR backend, if any.
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use super::ocr::{ImageFields, decode, encode, image_fields, recognized};
use super::{Cancellation, CancelledError, ToolError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_ocr::OcrIdentity;
use roomkit_tools_pdf::{PdfReadInput, PdfReadTool, PdfReading, PdfStep, PdfWorkspace};
use tokio_util::sync::CancellationToken;

/// What a call does around the recognitions, which Python awaits.
#[pyclass(name = "_PdfReadTool", frozen, module = "roomkit_tools._native")]
#[derive(Debug)]
pub(super) struct PythonPdfReadTool {
    workspace: PdfWorkspace,
}

#[pymethods]
impl PythonPdfReadTool {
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
        identity_json: Option<&str>,
        limits_json: &str,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let identity: Option<OcrIdentity> = identity_json.map(decode).transpose()?;
        let limits = decode(limits_json)?;
        let token = cancellation.token.clone();
        crate::runtime::future_into_py(py, async move {
            let workspace = until_cancelled(&token, PdfWorkspace::new(root)).await?;
            let workspace = match identity {
                Some(identity) => workspace.with_ocr_backend(&identity),
                None => Ok(workspace),
            };
            let workspace = workspace
                .and_then(|workspace| workspace.with_limits(limits))
                .map_err(|e| tool_error(&e))?;
            Ok(Self { workspace })
        })
    }

    #[staticmethod]
    fn definition_json() -> PyResult<String> {
        encode(&PdfReadTool::definition())
    }

    /// Check the arguments and give the call's deadline in seconds.
    fn timeout(&self, arguments_json: &str) -> PyResult<f64> {
        self.workspace
            .timeout(&decode(arguments_json)?)
            .map(|timeout| timeout.as_secs_f64())
            .map_err(|e| tool_error(&e))
    }

    /// Read up to the first page to recognize, or to the call's envelope.
    fn read<'py>(
        &self,
        py: Python<'py>,
        arguments_json: &str,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let input: PdfReadInput = decode(arguments_json)?;
        let workspace = self.workspace.clone();
        let token = cancellation.token.clone();
        crate::runtime::future_into_py(py, async move {
            PythonStep::new(until_cancelled(&token, workspace.read(input, token.clone())).await?)
        })
    }
}

async fn until_cancelled<T>(
    token: &CancellationToken,
    work: impl Future<Output = Result<T, roomkit_tools_core::ToolError>>,
) -> PyResult<T> {
    tokio::select! {
        biased;
        () = token.cancelled() => Err(CancelledError::new_err("pdf_read cancelled")),
        result = work => result.map_err(|e| tool_error(&e)),
    }
}

/// The call's envelope, or a reading to complete and the fields of the
/// `DecodedImage` to recognize for it.
#[derive(IntoPyObject)]
enum PythonStep {
    Done(String),
    Recognize((PythonPdfReading, ImageFields)),
}

impl PythonStep {
    fn new(step: PdfStep) -> PyResult<Self> {
        Ok(match step {
            PdfStep::Done(output) => Self::Done(encode(&output)?),
            PdfStep::Recognize(reading, image) => {
                let reading = Mutex::new(Some(reading));
                Self::Recognize((PythonPdfReading { reading }, image_fields(image)))
            }
        })
    }
}

/// A call waiting for a recognition, which holds one of the tool's slots.
#[pyclass(name = "_PdfReading", frozen, module = "roomkit_tools._native")]
#[derive(Debug)]
pub(super) struct PythonPdfReading {
    reading: Mutex<Option<Box<PdfReading>>>,
}

impl PythonPdfReading {
    fn take(&self) -> Option<Box<PdfReading>> {
        self.reading
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

#[pymethods]
impl PythonPdfReading {
    /// Complete the page with what the backend recognized, and read on.
    fn recognized<'py>(
        &self,
        py: Python<'py>,
        identity_json: &str,
        blocks_json: &str,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let (identity, blocks) = recognized(identity_json, blocks_json)?;
        let reading = self
            .take()
            .ok_or_else(|| ToolError::new_err("PDF page already completed"))?;
        let token = cancellation.token.clone();
        crate::runtime::future_into_py(py, async move {
            PythonStep::new(until_cancelled(&token, reading.recognized(identity, blocks)).await?)
        })
    }

    /// The envelope of the pages read before one whose recognition failed.
    fn partial(&self) -> PyResult<Option<String>> {
        let output = self.take().and_then(|reading| reading.partial());
        output.map(|output| encode(&output)).transpose()
    }

    /// End a call without a result.
    fn close(&self) {
        drop(self.take());
    }
}
