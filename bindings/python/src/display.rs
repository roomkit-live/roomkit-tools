//! Python access to Rust screen, overlay and desktop reference sessions.
use crate::{InvalidInputError, runtime::future_into_py, tool_error};
use pyo3::prelude::*;
use roomkit_tools_computer_use::{ClickSequence, DesktopViews, NativeCursor, NativeScreen};
use std::sync::Arc;
fn invalid(e: &serde_json::Error) -> PyErr {
    InvalidInputError::new_err(e.to_string())
}

#[pyclass(name = "_NativeScreen", frozen, module = "roomkit_tools._native")]
#[derive(Default)]
pub(super) struct Screen(Arc<NativeScreen>);
#[pymethods]
impl Screen {
    #[new]
    fn new() -> Self {
        Self::default()
    }
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.0.clone();
        future_into_py(py, async move {
            inner.start().await.map_err(|e| tool_error(&e))
        })
    }
    fn check(&self) -> PyResult<()> {
        self.0.check().map_err(|e| tool_error(&e))
    }
    fn sequence(&self) -> u64 {
        self.0.sequence()
    }
    fn frame(&self) -> PyResult<(Vec<u8>, u32, u32)> {
        self.0.frame().map_err(|e| tool_error(&e))
    }
    fn fresh_frame<'py>(&self, py: Python<'py>, after: u64) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.0.clone();
        future_into_py(py, async move {
            inner.fresh_frame(after).await.map_err(|e| tool_error(&e))
        })
    }
    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.0.clone();
        future_into_py(py, async move {
            inner.close().await;
            Ok(())
        })
    }
}

#[pyclass(name = "_NativeCursor", frozen, module = "roomkit_tools._native")]
#[derive(Default)]
pub(super) struct Cursor(Arc<NativeCursor>);
#[pymethods]
impl Cursor {
    #[new]
    fn new() -> Self {
        Self::default()
    }
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.0.clone();
        future_into_py(py, async move {
            inner.start().await.map_err(|e| tool_error(&e))
        })
    }
    fn check(&self) -> PyResult<()> {
        self.0.check().map_err(|e| tool_error(&e))
    }
    fn draw<'py>(&self, py: Python<'py>, event: &str) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.0.clone();
        let event = serde_json::from_str(event).map_err(|e| invalid(&e))?;
        future_into_py(py, async move {
            inner.draw(event).await.map_err(|e| tool_error(&e))
        })
    }
    fn update<'py>(
        &self,
        py: Python<'py>,
        status: &str,
        text: Option<String>,
        complete: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.0.clone();
        let status = serde_json::from_value(serde_json::json!(status)).map_err(|e| invalid(&e))?;
        future_into_py(py, async move {
            inner
                .update(status, text.as_deref(), complete)
                .await
                .map_err(|e| tool_error(&e))
        })
    }
    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let inner = self.0.clone();
        future_into_py(py, async move {
            inner.close().await;
            Ok(())
        })
    }
}

#[pyclass(name = "_DesktopViews", module = "roomkit_tools._native")]
#[derive(Default)]
pub(super) struct Views(std::sync::Mutex<DesktopViews>);
impl Views {
    fn state(&self) -> std::sync::MutexGuard<'_, DesktopViews> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
#[pymethods]
impl Views {
    #[new]
    fn new() -> Self {
        Self::default()
    }
    fn sequence(&self) -> u64 {
        self.state().sequence()
    }
    fn clear(&self) -> u64 {
        self.state().clear()
    }
    fn prepare(
        &self,
        py: Python<'_>,
        sequence: u64,
        jpeg: &[u8],
        width: u32,
        height: u32,
    ) -> PyResult<Vec<u8>> {
        py.detach(|| self.state().prepare(sequence, jpeg, width, height))
            .map_err(|e| tool_error(&e))
    }
    fn publish(&self, sequence: u64, dock: &str, blocks: &str) -> PyResult<String> {
        let dock = serde_json::from_str::<Vec<_>>(dock).map_err(|e| invalid(&e))?;
        let blocks = serde_json::from_str::<Vec<_>>(blocks).map_err(|e| invalid(&e))?;
        self.state()
            .publish(sequence, &dock, &blocks)
            .map_err(|e| tool_error(&e))
    }
    fn resolve(&self, py: Python<'_>, key: &str, jpeg: &[u8], dock: &str) -> PyResult<String> {
        let dock = serde_json::from_str::<Vec<_>>(dock).map_err(|e| invalid(&e))?;
        let target = py
            .detach(|| self.state().resolve(key, jpeg, &dock))
            .map_err(|e| tool_error(&e))?;
        serde_json::to_string(&target).map_err(|e| invalid(&e))
    }
}

#[pyclass(name = "_ClickSequence", module = "roomkit_tools._native")]
pub(super) struct Sequence(ClickSequence);
#[pymethods]
impl Sequence {
    #[new]
    fn new(steps: &str, sequence: u64) -> PyResult<Self> {
        let parsed = serde_json::from_str(steps).map_err(|e| invalid(&e))?;
        ClickSequence::new(parsed, sequence)
            .map(Self)
            .map_err(|e| tool_error(&e))
    }
    fn remaining(&self) -> usize {
        self.0.remaining()
    }
    fn candidate(&mut self, views: &Views, receipt: &str) -> PyResult<Option<String>> {
        let receipt = serde_json::from_str(receipt).map_err(|e| invalid(&e))?;
        self.0
            .candidate(&views.state(), &receipt)
            .map_err(|e| tool_error(&e))
    }
    fn accept_accessible(&mut self, views: &Views, label: &str, application: &str) -> PyResult<u8> {
        self.0
            .accept_accessible(&views.state(), label, application)
            .map_err(|e| tool_error(&e))
    }
    fn accept(&mut self, views: &Views, key: &str, application: &str) -> PyResult<u8> {
        self.0
            .accept(&views.state(), key, application)
            .map_err(|e| tool_error(&e))
    }
}
