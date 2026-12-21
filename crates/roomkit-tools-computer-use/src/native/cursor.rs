//! Host-side telemetry. Never keep arguments, typed text, labels or screenshots.
use super::{NativeDriver, Snapshot};
use crate::ComputerAction;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

const CAPACITY: usize = 64;
pub(super) type Queue = Arc<Mutex<VecDeque<Value>>>;

impl NativeDriver {
    /// Start or drain a shared, single-consumer feed of cursor events.
    /// The first call opts in. At most 64 events survive between calls.
    /// The host receives desktop points, never action arguments or window titles.
    #[must_use]
    pub fn cursor_events(&self) -> Vec<Value> {
        self.session
            .cursor
            .get_or_init(Queue::default)
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }
}

pub(super) fn kind(action: &ComputerAction) -> &'static str {
    match action {
        ComputerAction::ClickElement { .. } => "click_element",
        ComputerAction::DoubleClick { .. } => "double_click",
        ComputerAction::RightClick { .. } => "right_click",
        ComputerAction::Click { .. } => "click",
        ComputerAction::Drag { .. } => "drag",
        ComputerAction::FocusWindow {} => "focus_window",
        ComputerAction::Scroll { .. } => "scroll",
        ComputerAction::TypeText { .. } => "type_text",
        ComputerAction::PressKey { .. } => "press_key",
        ComputerAction::SetWindowFrame { .. } => "set_window_frame",
    }
}

impl Snapshot {
    pub(super) fn emit(&self, phase: &str, point: Option<[f64; 2]>) {
        let Some((queue, action)) = &self.cursor else {
            return;
        };
        let event = json!({
            "phase":phase, "action":action, "point":point,
            "frame":self.window.frame,"window":self.window.target.number,
        });
        push(queue, event);
    }
}

pub(super) fn push(queue: &Queue, event: Value) {
    if let Ok(mut queue) = queue.lock() {
        if queue.len() >= CAPACITY {
            queue.pop_front();
        }
        queue.push_back(event);
    }
}
