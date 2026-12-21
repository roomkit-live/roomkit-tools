//! Safe, synchronous OS boundary. No native reference escapes the worker.
#![allow(
    unsafe_code,
    reason = "macOS window, Accessibility and ScreenCaptureKit APIs require FFI"
)]

mod ax;
pub(super) use ax::keyboard_target;
pub(super) use ax::mouse::dispatch_mouse;
mod capture;
#[cfg(feature = "macos-desktop")]
pub mod desktop;
mod events;
mod foreground;
pub use foreground::{ForegroundInput, PointerHold, PointerTravel};

use super::{Platform, Result, Target, Window, check, stale};
use crate::MAX_WINDOWS;
use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType};
use objc2_core_graphics::{CGWindowListCopyWindowInfo, CGWindowListOption};
use roomkit_tools_core::ToolError;
use tokio_util::sync::CancellationToken;

pub(super) struct Mac;

impl Platform for Mac {
    fn windows(&self, cancel: &CancellationToken) -> Result<Vec<Window>> {
        let mut windows = visible(None, cancel)?;
        ax::prefer_focused_window(&mut windows);
        check(cancel)?;
        Ok(windows)
    }

    fn current(&self, target: Target) -> Result<Window> {
        visible(Some(target), &CancellationToken::new())?
            .into_iter()
            .next()
            .ok_or_else(stale)
    }

    fn accessibility(&self, window: &Window, cancel: &CancellationToken) -> Result<(String, bool)> {
        ax::read(window, cancel)
    }

    fn perform(
        &self,
        snapshot: &super::Snapshot,
        input: &crate::ComputerActInput,
        cancel: &CancellationToken,
    ) -> Result<super::Delivery> {
        ax::perform(snapshot, input, cancel)
    }

    fn capture(&self, window: &Window, cancel: &CancellationToken) -> Result<Vec<u8>> {
        capture::png(window, cancel)
    }
}

// Process creation time is part of the identity even if both numeric IDs are reused.
fn started(pid: i32) -> Option<(u64, u64)> {
    let mut bsd = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let bytes = i32::try_from(size_of::<libc::proc_bsdinfo>()).ok()?;
    // SAFETY: the selector writes proc_bsdinfo, and we require the full result.
    unsafe {
        let copied = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            bsd.as_mut_ptr().cast(),
            bytes,
        );
        if copied != bytes {
            return None;
        }
        let info = bsd.assume_init();
        Some((info.pbi_start_tvsec, info.pbi_start_tvusec))
    }
}

type Info = CFDictionary<CFString, CFType>;

fn number(dict: &Info, key: &str) -> Option<i64> {
    dict.get(&CFString::from_str(key))?
        .downcast_ref::<CFNumber>()?
        .as_i64()
}

fn label(dict: &Info, key: &str) -> Option<String> {
    Some(
        dict.get(&CFString::from_str(key))?
            .downcast_ref::<CFString>()?
            .to_string(),
    )
}

fn describe(dict: &Info, only: Option<Target>) -> Option<Window> {
    if number(dict, "kCGWindowLayer")? != 0 {
        return None;
    }
    let id = u32::try_from(number(dict, "kCGWindowNumber")?).ok()?;
    let pid = i32::try_from(number(dict, "kCGWindowOwnerPID")?).ok()?;
    if only.is_some_and(|t| t.number != id || t.pid != pid) {
        return None;
    }
    let target = Target {
        pid,
        started: started(pid)?,
        number: id,
    };
    if only.is_some_and(|t| t != target) {
        return None;
    }
    let bounds = dict.get(&CFString::from_str("kCGWindowBounds"))?;
    // SAFETY: CGWindow bounds are a CGRect dictionary with string keys and CF values.
    let rect: &Info = unsafe { bounds.downcast_ref::<CFDictionary>()?.cast_unchecked() };
    let coordinate = |name| {
        rect.get(&CFString::from_str(name))?
            .downcast_ref::<CFNumber>()?
            .as_f64()
    };
    let frame = [
        coordinate("X")?,
        coordinate("Y")?,
        coordinate("Width")?,
        coordinate("Height")?,
    ];
    if !frame.iter().all(|v| v.is_finite()) || frame[2] <= 0.0 || frame[3] <= 0.0 {
        return None;
    }
    Some(Window {
        target,
        frame,
        application: label(dict, "kCGWindowOwnerName"),
        title: label(dict, "kCGWindowName").unwrap_or_default(),
    })
}

fn visible(only: Option<Target>, cancel: &CancellationToken) -> Result<Vec<Window>> {
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let raw = CGWindowListCopyWindowInfo(options, 0)
        .ok_or_else(|| ToolError::UnsupportedResource("No graphical desktop session.".into()))?;
    // SAFETY: CGWindowListCopyWindowInfo returns an array of window info
    // dictionaries keyed by CFString, each value is a CF object.
    let info = unsafe { raw.cast_unchecked::<Info>() };
    let mut windows = Vec::new();
    for entry in info.iter() {
        check(cancel)?;
        if let Some(window) = describe(&entry, only) {
            windows.push(window);
            if only.is_some() || windows.len() > MAX_WINDOWS {
                break;
            }
        }
    }
    Ok(windows)
}
