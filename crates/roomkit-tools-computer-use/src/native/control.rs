//! Host-only one-window binding. A checked observation authorizes at most one input.
use super::{NativeDriver, Result, Target, Window, check, stale};
use crate::{
    ComputerActInput, ComputerActResult, ComputerAction, ComputerInspectWindowInput,
    ComputerObservation, capture::PixelSize,
};
use roomkit_tools_core::{Output, ToolError};
#[cfg(any(test, target_os = "macos"))]
use std::hash::{BuildHasher, RandomState};
use std::{fmt::Write as _, sync::Arc};
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio_util::sync::CancellationToken;

pub(super) type Permit = OwnedMutexGuard<Option<Snapshot>>;

pub(super) struct Binding {
    id: String,
    target: Target,
    last: Arc<Mutex<Option<Snapshot>>>,
}

pub(super) struct Snapshot {
    pub(super) window: Window,
    pub(super) cursor: Option<(super::cursor::Queue, &'static str)>,
    pub(super) pixels: Option<PixelSize>,
    // No raw accessibility payload or screenshot is retained.
    #[cfg(any(test, target_os = "macos"))]
    fingerprint: (RandomState, u64),
}

impl Snapshot {
    pub(super) fn new(window: Window, pixels: Option<PixelSize>, tree: &str) -> Self {
        #[cfg(not(any(test, target_os = "macos")))]
        let _ = tree;
        Self {
            window,
            cursor: None,
            pixels,
            #[cfg(any(test, target_os = "macos"))]
            fingerprint: {
                let salt = RandomState::new();
                let value = salt.hash_one(tree);
                (salt, value)
            },
        }
    }

    #[cfg(any(test, target_os = "macos"))]
    pub(super) fn check_tree(&self, tree: &str) -> Result<()> {
        if self.fingerprint.0.hash_one(tree) != self.fingerprint.1 {
            return Err(inspect_again());
        }
        Ok(())
    }

    pub(super) fn point(&self, x: u32, y: u32) -> Result<[f64; 2]> {
        let size = self.pixels.as_ref().ok_or_else(|| {
            ToolError::InvalidInput(
                "Inspect the target with include_screenshot=true before pointer input.".into(),
            )
        })?;
        if x >= size.width || y >= size.height {
            return Err(ToolError::InvalidInput(
                "Point is outside the last window capture.".into(),
            ));
        }
        let [left, top, w, h] = self.window.frame;
        Ok([
            left + (f64::from(x) + 0.5) * w / f64::from(size.width),
            top + (f64::from(y) + 0.5) * h / f64::from(size.height),
        ])
    }

    fn validate(&self, action: &ComputerAction) -> Result<()> {
        match *action {
            ComputerAction::RightClick { .. } | ComputerAction::DoubleClick { .. } => {
                return Err(ToolError::UnsupportedResource(
                    "Window double-click and right-click require Cua Driver.".into(),
                ));
            }
            ComputerAction::Click { x, y } | ComputerAction::Scroll { x, y, .. } => {
                self.point(x, y)?;
            }
            ComputerAction::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
            } => {
                self.point(from_x, from_y)?;
                self.point(to_x, to_y)?;
            }
            ComputerAction::PressKey { .. }
            | ComputerAction::ClickElement { .. }
            | ComputerAction::TypeText { .. }
            | ComputerAction::FocusWindow {}
            | ComputerAction::SetWindowFrame { .. } => {}
        }
        Ok(())
    }
}

pub(super) fn inspect_again() -> ToolError {
    ToolError::UnsupportedResource("Inspect the bound window again before sending input.".into())
}

impl NativeDriver {
    /// Enable input to one window returned by this driver's listing. The host
    /// chooses the handle once. Inspect it after binding and before each action.
    ///
    /// # Errors
    /// Returns an error for unknown handles or an already bound or stopped driver.
    pub fn enable_control(&self, window_id: &str) -> Result<()> {
        let target = self.target(window_id)?;
        check(&self.session.stop)?;
        self.session
            .control
            .set(Binding {
                id: window_id.into(),
                target,
                last: Arc::default(),
            })
            .map_err(|_| {
                ToolError::AccessRefused("This driver is already bound to a window.".into())
            })
    }

    /// Resolve the host-bound foreground window for an external input engine.
    /// The OS PID, numeric `window_id` and `text_entry` flag are for immediate
    /// host use only. No input is sent and no field value is returned.
    ///
    /// # Errors
    /// Refuses unbound, stopped, ambiguous, protected or unfocused targets.
    pub async fn keyboard_target(&self, cancel: &CancellationToken) -> Result<serde_json::Value> {
        let bound = self.session.control.get().ok_or_else(inspect_again)?;
        let mut permit = self
            .permit(&bound.id, cancel)
            .await?
            .ok_or_else(inspect_again)?;
        let target = bound.target;
        let stop = self.session.stop.clone();
        self.run(cancel, move |os, token| {
            check(&stop)?;
            // A handoff invalidates any unused authorization for native input.
            *permit = None;
            let window = os.current(target)?;
            if window.target != target {
                return Err(stale());
            }
            #[cfg(target_os = "macos")]
            {
                let result = super::macos::keyboard_target(&window, token)?;
                check(&stop)?;
                Ok(result)
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = token;
                Err(stale())
            }
        })
        .await
    }

    /// Permanently stop this driver's input, including queued calls and clones.
    /// An already delivered input cannot be undone. Reads remain available.
    pub fn stop(&self) {
        self.session.stop.cancel();
    }

    pub(super) fn target(&self, id: &str) -> Result<Target> {
        self.session
            .handles
            .lock()
            .map_err(|_| stale())?
            .get(id)
            .copied()
            .ok_or_else(stale)
    }

    pub(super) async fn permit(
        &self,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<Permit>> {
        let Some(binding) = self.session.control.get().filter(|b| b.id == id) else {
            return Ok(None);
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(ToolError::Cancelled),
            permit = tokio::time::timeout(super::DEADLINE,Arc::clone(&binding.last).lock_owned()) => permit.map(Some).map_err(|_| ToolError::LimitExceeded("Window is busy.".into())),
        }
    }

    pub(super) async fn send_action(
        &self,
        input: ComputerActInput,
        cancel: &CancellationToken,
    ) -> Result<Output<ComputerActResult>> {
        let binding = self.session.control.get().ok_or_else(|| {
            ToolError::UnsupportedResource("This desktop backend only supports observation.".into())
        })?;
        if binding.id != input.window_id {
            return Err(ToolError::AccessRefused(
                "Only the host-selected window can receive input.".into(),
            ));
        }
        input.action.validate()?;
        if input.delivery_mode.is_some()
            && matches!(
                input.action,
                ComputerAction::FocusWindow {} | ComputerAction::SetWindowFrame { .. }
            )
        {
            return Err(ToolError::InvalidInput(
                "Omit delivery_mode for set_window_frame or focus_window.".into(),
            ));
        }
        let mut permit = self
            .permit(&input.window_id, cancel)
            .await?
            .ok_or_else(stale)?;
        let target = self.target(&input.window_id)?;
        if target != binding.target {
            return Err(stale());
        }
        let window_id = input.window_id.clone();
        let after = input.observe;
        let cursor = self.session.cursor.get().cloned();
        // Keep the permit with the worker until all held events have been
        // released, even if the caller drops its future during delivery.
        let (delivery, permit) = self
            .run(&self.session.stop, move |os, token| {
                let mut snapshot = permit.take().ok_or_else(inspect_again)?;
                snapshot.validate(&input.action)?;
                if os.current(target)? != snapshot.window {
                    return Err(inspect_again());
                }
                check(token)?;
                snapshot.cursor = cursor.map(|q| (q, super::cursor::kind(&input.action)));
                let result = os.perform(&snapshot, &input, token);
                snapshot.emit(
                    match &result {
                        Ok(_) => "sent",
                        Err(ToolError::Cancelled) => "cancelled",
                        Err(ToolError::AccessRefused(_)) => "blocked",
                        Err(_) => "failed",
                    },
                    None,
                );
                Ok((result?, permit))
            })
            .await?;
        let mut receipt = ComputerActResult {
            window_id: window_id.clone(),
            effect: Some(delivery.effect.into()),
            message: delivery.message.into(),
            observation: None,
        };
        let mut text = receipt.message.clone();
        if let Some(mode) = after {
            let request = ComputerInspectWindowInput {
                window_id,
                include_screenshot: matches!(mode, ComputerObservation::Screenshot),
                coordinate_grid: false,
            };
            match self
                .inspect_locked(request, target, Some(permit), cancel)
                .await
            {
                Ok(output) => {
                    text.push_str("\nWindow after this action\n");
                    text.push_str(&output.text);
                    receipt.observation = Some(output.data);
                }
                Err(ToolError::Cancelled) => return Err(ToolError::Cancelled),
                Err(e) => {
                    let _ = write!(
                        receipt.message,
                        " Follow-up observation failed: {}. Inspect before sending more input.",
                        e.to_string().trim_end_matches('.')
                    );
                    text.clone_from(&receipt.message);
                }
            }
        }
        Ok(Output::new(receipt, text))
    }
}
