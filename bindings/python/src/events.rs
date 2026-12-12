//! Own the native event streams while Python consumes them with async for.
use std::{path::PathBuf, pin::Pin, sync::Arc};

use futures_core::Stream;
use pyo3::prelude::*;
use roomkit_tools_desktop::events::DesktopContextSource;
use roomkit_tools_fs::events::FolderEventSource;
use roomkit_tools_network::NetworkLimits;
use roomkit_tools_network::events::NetworkEventSource;
use roomkit_tools_schedule::{Schedule, ScheduleEventSource};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::{InvalidInputError, ToolError, tool_error};

#[pyclass(name = "_Schedule", frozen, module = "roomkit_tools._native")]
#[derive(Debug)]
pub(super) struct PythonSchedule(Schedule);

#[pymethods]
impl PythonSchedule {
    #[new]
    #[pyo3(signature = (once=None, interval_seconds=None, cron=None, timezone=None, anchor=None))]
    fn new(
        once: Option<&str>,
        interval_seconds: Option<u64>,
        cron: Option<&str>,
        timezone: Option<&str>,
        anchor: Option<&str>,
    ) -> PyResult<Self> {
        Schedule::new(once, interval_seconds, cron, timezone, anchor)
            .map(Self)
            .map_err(|e| tool_error(&e))
    }

    fn next_after(&self, after: &str) -> PyResult<Option<String>> {
        self.0.next_after(after).map_err(|e| tool_error(&e))
    }
}

#[derive(Debug)]
enum Source {
    Folder(FolderEventSource),
    Desktop(DesktopContextSource),
    Network(NetworkEventSource),
    Schedule(ScheduleEventSource),
}

async fn next<S, E>(stream: &mut S) -> PyResult<Option<String>>
where
    S: Stream<Item = Result<E, roomkit_tools_core::ToolError>> + Unpin,
    E: serde::Serialize,
{
    let event = std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await;
    event
        .transpose()
        .map_err(|e| tool_error(&e))?
        .map(|e| {
            serde_json::to_string(&e)
                .map_err(|_| ToolError::new_err("Unable to serialize the event"))
        })
        .transpose()
}

#[pyclass(name = "_EventStream", frozen, module = "roomkit_tools._native")]
#[derive(Debug)]
pub(super) struct EventStream {
    source: Arc<Mutex<Option<Source>>>,
    stop: CancellationToken,
}

impl EventStream {
    fn of(source: Source) -> Self {
        Self {
            source: Arc::new(Mutex::new(Some(source))),
            stop: CancellationToken::new(),
        }
    }
}

#[pymethods]
impl EventStream {
    #[staticmethod]
    #[pyo3(signature = (folder, wait_for_stable=None, poll_interval_ms=None))]
    fn folder(
        py: Python<'_>,
        folder: PathBuf,
        wait_for_stable: Option<bool>,
        poll_interval_ms: Option<u64>,
    ) -> PyResult<Bound<'_, PyAny>> {
        crate::runtime::future_into_py(py, async move {
            let source = FolderEventSource::new(folder, wait_for_stable, poll_interval_ms)
                .await
                .map_err(|e| tool_error(&e))?;
            Ok(Self::of(Source::Folder(source)))
        })
    }

    #[staticmethod]
    #[pyo3(signature = (applications, domains=None, keyboard_activity=None))]
    fn desktop(
        applications: Vec<String>,
        domains: Option<Vec<String>>,
        keyboard_activity: Option<bool>,
    ) -> PyResult<Self> {
        DesktopContextSource::new(applications, domains, keyboard_activity)
            .map(|s| Self::of(Source::Desktop(s)))
            .map_err(|e| tool_error(&e))
    }

    #[staticmethod]
    #[pyo3(signature = (applications, domains, keyboard_activity=None))]
    fn desktop_with_browser_keyboard_activity(
        applications: Vec<String>,
        domains: Vec<String>,
        keyboard_activity: Option<bool>,
    ) -> PyResult<Self> {
        DesktopContextSource::with_browser_keyboard_activity(
            applications,
            domains,
            keyboard_activity,
        )
        .map(|s| Self::of(Source::Desktop(s)))
        .map_err(|e| tool_error(&e))
    }

    #[staticmethod]
    #[pyo3(signature = (options_json, known=None, grace_period_ms=None))]
    fn network<'py>(
        py: Python<'py>,
        options_json: &str,
        known: Option<Vec<String>>,
        grace_period_ms: Option<u64>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let limits: NetworkLimits = serde_json::from_str(options_json)
            .map_err(|e| InvalidInputError::new_err(e.to_string()))?;
        crate::runtime::future_into_py(py, async move {
            let source = NetworkEventSource::new(known, grace_period_ms, limits)
                .await
                .map_err(|e| tool_error(&e))?;
            Ok(Self::of(Source::Network(source)))
        })
    }

    #[staticmethod]
    fn schedule(schedule: &PythonSchedule) -> Self {
        Self::of(Source::Schedule(ScheduleEventSource::new(
            schedule.0.clone(),
        )))
    }

    fn close(&self) -> PyResult<()> {
        crate::fork::ensure_unforked()?;
        self.stop.cancel();
        if let Ok(mut state) = self.source.try_lock() {
            *state = None;
        }
        Ok(())
    }

    fn next<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let state = Arc::clone(&self.source);
        let stop = self.stop.clone();
        crate::runtime::future_into_py(py, async move {
            let mut state = state.lock().await;
            // Own the stream across the await: cancelling the Python read also
            // drops any native helper or scan already in flight.
            let Some(mut source) = state.take() else {
                return Ok(None);
            };
            let event = tokio::select! { biased;
                () = stop.cancelled() => return Ok(None),
                event = async { match &mut source {
                    Source::Folder(s) => next(s).await,
                    Source::Desktop(s) => next(s).await,
                    Source::Network(s) => next(s).await,
                    Source::Schedule(s) => next(s).await,
                } } => event?,
            };
            if event.is_some() {
                *state = Some(source);
            }
            Ok(event)
        })
    }
}
