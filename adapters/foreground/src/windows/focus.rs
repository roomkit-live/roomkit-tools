//! The foreground window and focus restoration.
//!
//! The host compares an opaque identity for equality only. On Windows it names
//! a top-level window and the dialogs it owns, not a process: every UWP app
//! shares ApplicationFrameHost, and two windows of one process can hold
//! different documents. Identities stay negative so they never collide with
//! the host's real process ID.
use super::Shared;
use std::{collections::HashMap, sync::Mutex};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        GA_ROOTOWNER, GetAncestor, GetForegroundWindow, GetShellWindow, GetWindowThreadProcessId,
        IsIconic, IsWindow, IsWindowVisible, SetForegroundWindow,
    },
};

/// Identities seen recently, to find the window again for restoration.
#[derive(Default)]
pub(super) struct Identities(Mutex<HashMap<i32, isize>>);

const REMEMBERED: usize = 1024;

pub(super) fn identity_of(handle: isize) -> i32 {
    (handle as usize as u32 | 0x8000_0000) as i32
}

impl Identities {
    /// The identity of the top-level window that owns this one.
    pub(super) fn of(&self, window: HWND) -> i32 {
        let root = root_owner(window);
        let identity = identity_of(root.0 as isize);
        if let Ok(mut known) = self.0.lock() {
            if known.len() >= REMEMBERED && !known.contains_key(&identity) {
                known.clear();
            }
            known.insert(identity, root.0 as isize);
        }
        identity
    }

    fn window(&self, identity: i32) -> Option<HWND> {
        let handle = *self.0.lock().ok()?.get(&identity)?;
        Some(HWND(handle as *mut _))
    }

    /// The external window with the keyboard. None while the host has it.
    pub(super) fn front(&self) -> Option<i32> {
        let root = root_owner(foreground()?);
        (!own(root)).then(|| self.of(root))
    }

    /// Whether the window behind this identity has closed or been hidden.
    pub(super) fn exited(&self, identity: i32) -> bool {
        self.window(identity).is_some_and(|window| !usable(window))
    }
}

pub(super) fn root_owner(window: HWND) -> HWND {
    // SAFETY: GetAncestor accepts any handle and returns null when invalid.
    let root = unsafe { GetAncestor(window, GA_ROOTOWNER) };
    if root.is_invalid() { window } else { root }
}

pub(super) fn process(window: HWND) -> u32 {
    let mut process = 0;
    // SAFETY: the pointer refers to a local u32 for the duration of the call.
    unsafe { GetWindowThreadProcessId(window, Some(&raw mut process)) };
    process
}

pub(super) fn own(window: HWND) -> bool {
    process(window) == std::process::id()
}

pub(super) fn foreground() -> Option<HWND> {
    // SAFETY: no arguments. The result can be null during a switch.
    let window = unsafe { GetForegroundWindow() };
    (!window.is_invalid()).then_some(window)
}

fn usable(window: HWND) -> bool {
    // SAFETY: these predicates accept any handle value.
    unsafe { IsWindow(Some(window)).as_bool() && IsWindowVisible(window).as_bool() }
}

impl Shared {
    /// Give the keyboard back to the target after the host took it, for example
    /// after a click on its window. Never take it from another external window.
    pub(super) fn restore(&self, target: Option<i32>) {
        let Some(window) = target.and_then(|target| self.identities.window(target)) else {
            return;
        };
        // SAFETY: IsIconic accepts any handle value.
        if self.identities.front().is_some()
            || !usable(window)
            || unsafe { IsIconic(window).as_bool() }
        {
            return;
        }
        // SAFETY: the host is the foreground process here, as Windows requires.
        let restored = unsafe { SetForegroundWindow(window).as_bool() };
        self.host.trace(format_args!("focus · restored={restored}"));
    }

    /// Hand the keyboard to the desktop after the previous window closed and
    /// Windows chose no successor.
    pub(super) fn restore_desktop(&self) -> bool {
        if self.identities.front().is_some() {
            return false;
        }
        // SAFETY: GetShellWindow takes no arguments and may return null.
        let shell = unsafe { GetShellWindow() };
        // SAFETY: as above, the host or no process holds the foreground.
        !shell.is_invalid() && unsafe { SetForegroundWindow(shell).as_bool() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identities_are_negative_and_never_name_a_process() {
        for handle in [0x0001_0042, 0x7fff_fffe, 0x1_0000_0042] {
            assert!(identity_of(handle) < 0);
        }
        assert_ne!(identity_of(0x0001_0042), identity_of(0x0001_0044));
    }
}
