//! Synchronous, host-only macOS inspection and supervised input. No model tools.
use crate::{fork::ensure_unforked, tool_error};
use pyo3::{exceptions::PyTypeError, prelude::*, types::PyBool};
use roomkit_tools_computer_use::{
    DesktopWindow, ForegroundInput, PointerHold, PointerTravel,
    desktop::{self, inspect},
};
use std::{cell::RefCell, rc::Rc};

type Point = (u32, u32);
type Window = (i32, u32, u32, u32, u32, u32);
type Frame = (
    Option<i32>,
    (Vec<u8>, u32, u32),
    Vec<Window>,
    Vec<Window>,
    Vec<Window>,
);

fn window(w: DesktopWindow) -> Window {
    (w.owner, w.id, w.left, w.top, w.right, w.bottom)
}

#[pyfunction]
fn _capture(py: Python<'_>, pid: i32) -> PyResult<Frame> {
    ensure_unforked()?;
    let frame = py
        .detach(|| desktop::capture(pid))
        .map_err(|e| tool_error(&e))?;
    let (width, height) = frame.pixels.dimensions();
    Ok((
        frame.keyboard_owner,
        (frame.pixels.into_raw(), width, height),
        frame.windows.into_iter().map(window).collect(),
        frame.background.into_iter().map(window).collect(),
        frame.panels.into_iter().map(window).collect(),
    ))
}

#[pyfunction]
fn _sheet_button(point: Point, windows: Vec<Window>) -> PyResult<Option<(Window, u64)>> {
    ensure_unforked()?;
    let windows: Vec<_> = windows
        .into_iter()
        .map(|(owner, id, left, top, right, bottom)| DesktopWindow {
            owner,
            id,
            left,
            top,
            right,
            bottom,
        })
        .collect();
    Ok(inspect::sheet_button(point, &windows).map(|(w, key)| (window(w), key)))
}

// Each read goes directly to the corresponding native query. No synthetic input.
macro_rules! query {
    ($name:ident, $function:path, ($($arg:ident: $ty:ty),*) -> $result:ty) => {
        #[pyfunction]
        fn $name($($arg: $ty),*) -> PyResult<$result> {
            ensure_unforked()?;
            Ok($function($($arg),*))
        }
    };
}

query!(_focused_pid, inspect::focused_pid, () -> Option<i32>);
query!(_focused_labels, inspect::focused_labels, () -> Option<Vec<String>>);
query!(_focused_secure, inspect::focused_secure, () -> bool);
query!(_focused_text, inspect::focused_text, () -> Option<bool>);
query!(_application_exited, inspect::application_exited, (pid: i32) -> bool);
query!(_has_modal_dialog, inspect::has_modal_dialog, (pid: i32) -> bool);
query!(_button_labels, inspect::button_labels, (point: Point) -> Option<Vec<String>>);
query!(_control_labels, inspect::control_labels, (point: Point) -> Option<Vec<String>>);
query!(_close_owner, inspect::close_owner, (point: Point) -> Option<i32>);
query!(_menu_bar_item, inspect::menu_bar_item, (point: Point) -> Option<u64>);
query!(_panel_hit, inspect::panel_hit, (point: Point) -> Option<(i32, Option<u64>)>);
query!(_quit_menu_item, inspect::quit_menu_item, (pid: i32, point: Point) -> bool);
query!(_foreground_pid, ForegroundInput::foreground_pid, () -> Option<i32>);

#[pyfunction]
fn _check_ready(pid: i32, at: Option<Point>) -> PyResult<Point> {
    ensure_unforked()?;
    ForegroundInput::check_ready(pid, at).map_err(|e| tool_error(&e))
}

#[pyclass(name = "_PointerTravel", module = "roomkit_tools._native")]
#[derive(Default)]
struct Travel(Option<PointerTravel>);

#[pymethods]
impl Travel {
    #[new]
    fn new() -> Self {
        Self::default()
    }

    fn advance(&mut self, point: Point) -> PyResult<bool> {
        ensure_unforked()?;
        PointerTravel::advance(&mut self.0, point).map_err(|e| tool_error(&e))
    }
}

type CallbackError = Rc<RefCell<Option<PyErr>>>;

// A hold owns one native button-up event and must remain on its writer thread.
#[pyclass(name = "_PointerHold", unsendable, module = "roomkit_tools._native")]
struct Hold {
    inner: Option<PointerHold>,
    error: CallbackError,
}

#[pymethods]
impl Hold {
    #[staticmethod]
    fn from_release(point: Point, pid: i32, release: Py<PyAny>, py: Python<'_>) -> PyResult<Self> {
        ensure_unforked()?;
        if !release.bind(py).is_callable() {
            return Err(PyTypeError::new_err("release must be callable"));
        }
        let error = CallbackError::default();
        let failure = error.clone();
        let inner = PointerHold::from_release(point, pid, move || {
            Python::try_attach(|py| {
                if let Err(err) = release.call0(py) {
                    *failure.borrow_mut() = Some(err);
                }
            });
            Ok(())
        });
        Ok(Self {
            inner: Some(inner),
            error,
        })
    }

    fn poll(&mut self) -> PyResult<bool> {
        ensure_unforked()?;
        let result = self.inner.as_mut().map_or(Ok(true), PointerHold::poll);
        if let Some(err) = self.error.take() {
            return Err(err);
        }
        result.map_err(|e| tool_error(&e))
    }

    fn release(&mut self) -> PyResult<()> {
        ensure_unforked()?;
        drop(self.inner.take());
        self.error.take().map_or(Ok(()), Err)
    }
}

#[pyfunction]
fn _foreground_input(
    kind: &str,
    args: &Bound<'_, PyAny>,
    pid: i32,
    still_target: &Bound<'_, PyAny>,
    wait: bool,
) -> PyResult<Option<Hold>> {
    ensure_unforked()?;
    let key: String;
    let modifiers: Vec<String>;
    let text: String;
    let input = match kind {
        "Move" => ForegroundInput::Move(args.extract()?),
        "Click" => ForegroundInput::Click(args.extract()?),
        "RightClick" => ForegroundInput::RightClick(args.extract()?),
        "LongPress" => ForegroundInput::LongPress(args.extract()?),
        "DoubleClick" => ForegroundInput::DoubleClick(args.extract()?),
        "Scroll" => {
            let (point, lines) = args.extract()?;
            ForegroundInput::Scroll(point, lines)
        }
        "Press" => {
            (key, modifiers) = args.extract()?;
            ForegroundInput::Press(&key, &modifiers)
        }
        "Text" => {
            text = args.extract()?;
            ForegroundInput::Text(&text)
        }
        _ => return Err(PyTypeError::new_err("unknown foreground input")),
    };
    // Rust may recheck between clicks or chunks. Deny on any Python error,
    // including an awaitable or another truthy object in place of a bool.
    let error = RefCell::new(None);
    let verify = || match still_target.call0().and_then(|v| {
        if !v.is_instance_of::<PyBool>() {
            return Err(PyTypeError::new_err("still_target must return a bool"));
        }
        v.extract::<bool>()
    }) {
        Ok(allowed) => allowed,
        Err(err) => {
            error.replace(Some(err));
            false
        }
    };
    let result = if wait {
        input.send(pid, verify).map(|()| None)
    } else {
        input.begin(pid, verify)
    };
    if let Some(err) = error.take() {
        return Err(err);
    }
    Ok(result.map_err(|e| tool_error(&e))?.map(|inner| Hold {
        inner: Some(inner),
        error: CallbackError::default(),
    }))
}

pub(super) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<Hold>()?;
    module.add_class::<Travel>()?;
    module.add_function(wrap_pyfunction!(_capture, module)?)?;
    module.add_function(wrap_pyfunction!(_sheet_button, module)?)?;
    module.add_function(wrap_pyfunction!(_focused_pid, module)?)?;
    module.add_function(wrap_pyfunction!(_focused_labels, module)?)?;
    module.add_function(wrap_pyfunction!(_focused_secure, module)?)?;
    module.add_function(wrap_pyfunction!(_focused_text, module)?)?;
    module.add_function(wrap_pyfunction!(_application_exited, module)?)?;
    module.add_function(wrap_pyfunction!(_has_modal_dialog, module)?)?;
    module.add_function(wrap_pyfunction!(_button_labels, module)?)?;
    module.add_function(wrap_pyfunction!(_control_labels, module)?)?;
    module.add_function(wrap_pyfunction!(_close_owner, module)?)?;
    module.add_function(wrap_pyfunction!(_menu_bar_item, module)?)?;
    module.add_function(wrap_pyfunction!(_panel_hit, module)?)?;
    module.add_function(wrap_pyfunction!(_quit_menu_item, module)?)?;
    module.add_function(wrap_pyfunction!(_foreground_pid, module)?)?;
    module.add_function(wrap_pyfunction!(_check_ready, module)?)?;
    module.add_function(wrap_pyfunction!(_foreground_input, module)?)?;
    Ok(())
}
