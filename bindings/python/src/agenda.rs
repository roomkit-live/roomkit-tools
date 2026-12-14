//! Share native validation and rendering with Python's injected providers.
use super::{Cancellation, InvalidInputError, UnsupportedResourceError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_agenda::{
    AgendaTool, AppleCalendar, AppleReminders, CalendarBackend, GetAgendaInput, GetRemindersInput,
    ReminderBackend, RemindersTool, render_agenda, render_reminders, resolve_day,
};

#[pyclass(name = "_AgendaContract", frozen, module = "roomkit_tools._native")]
pub(super) struct PythonAgendaContract;

fn malformed() -> PyErr {
    UnsupportedResourceError::new_err("Malformed calendar or reminder result")
}

#[pymethods]
impl PythonAgendaContract {
    #[staticmethod]
    fn apple_provider(reminders: bool) -> (String, bool) {
        if reminders {
            let backend = AppleReminders::new();
            (backend.name().to_owned(), backend.is_available())
        } else {
            let backend = AppleCalendar::new();
            (backend.name().to_owned(), backend.is_available())
        }
    }

    #[staticmethod]
    fn definition_json(reminders: bool) -> PyResult<String> {
        let def = if reminders {
            RemindersTool::definition()
        } else {
            AgendaTool::definition()
        };
        serde_json::to_string(&def).map_err(|_| malformed())
    }

    #[staticmethod]
    fn resolve(arguments: &str, reminders: bool) -> PyResult<Option<String>> {
        let date = if reminders {
            serde_json::from_str::<GetRemindersInput>(arguments).map(|a| a.date)
        } else {
            serde_json::from_str::<GetAgendaInput>(arguments).map(|a| a.date)
        }
        .map_err(|_| InvalidInputError::new_err("Expected only an optional date"))?;
        resolve_day(date.as_deref(), reminders).map_err(|e| tool_error(&e))
    }

    #[staticmethod]
    fn render(
        provider: &str,
        date: Option<String>,
        rows: &str,
        reminders: bool,
    ) -> PyResult<String> {
        if reminders {
            let items = serde_json::from_str(rows).map_err(|_| malformed())?;
            let output = render_reminders(provider, date, items).map_err(|e| tool_error(&e))?;
            serde_json::to_string(&output)
        } else {
            let items = serde_json::from_str(rows).map_err(|_| malformed())?;
            let output = render_agenda(provider, date.ok_or_else(malformed)?, items)
                .map_err(|e| tool_error(&e))?;
            serde_json::to_string(&output)
        }
        .map_err(|_| malformed())
    }

    #[staticmethod]
    fn apple_events<'py>(
        py: Python<'py>,
        date: String,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let token = cancellation.token.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            let rows = AppleCalendar::new()
                .events(&date, &token)
                .await
                .map_err(|e| tool_error(&e))?;
            serde_json::to_string(&rows).map_err(|_| malformed())
        })
    }

    #[staticmethod]
    fn apple_reminders<'py>(
        py: Python<'py>,
        date: Option<String>,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let token = cancellation.token.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            let rows = AppleReminders::new()
                .reminders(date.as_deref(), &token)
                .await
                .map_err(|e| tool_error(&e))?;
            serde_json::to_string(&rows).map_err(|_| malformed())
        })
    }
}
