//! The foreground window and focus restoration.
//!
//! The host compares an opaque identity for equality only. On Windows it names
//! a top-level window and the dialogs it owns, not a process: every UWP app
//! shares ApplicationFrameHost, and two windows of one process can hold
//! different documents. Identities stay negative so they never collide with
//! the host's real process ID.
use super::Shared;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicIsize, Ordering},
    },
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND},
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{
            FindWindowExW, GA_ROOTOWNER, GetAncestor, GetClassNameW, GetForegroundWindow,
            GetShellWindow, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
            SetForegroundWindow,
        },
    },
    core::{PWSTR, w},
};

/// Identities seen recently, to find the window again for restoration.
#[derive(Default)]
pub(super) struct Identities {
    known: Mutex<HashMap<i32, isize>>,
    /// The last external window with the keyboard. A dialog counts for itself:
    /// it can be on another monitor than the window that owns it.
    front: AtomicIsize,
}

const REMEMBERED: usize = 1024;
// The empty desktop, with or without a slideshow behind its icons.
const DESKTOPS: [&str; 2] = ["Progman", "WorkerW"];

pub(super) fn identity_of(handle: isize) -> i32 {
    (handle as usize as u32 | 0x8000_0000) as i32
}

impl Identities {
    /// The identity of the top-level window that owns this one.
    pub(super) fn of(&self, window: HWND) -> i32 {
        let root = root_owner(window);
        let identity = identity_of(root.0 as isize);
        if let Ok(mut known) = self.known.lock() {
            if known.len() >= REMEMBERED && !known.contains_key(&identity) {
                known.clear();
            }
            known.insert(identity, root.0 as isize);
        }
        identity
    }

    fn window(&self, identity: i32) -> Option<HWND> {
        let handle = *self.known.lock().ok()?.get(&identity)?;
        Some(HWND(handle as *mut _))
    }

    /// The external window with the keyboard. None while the host has it.
    pub(super) fn front(&self) -> Option<i32> {
        let window = foreground()?;
        let root = root_owner(window);
        (!own(root)).then(|| {
            self.front.store(window.0 as isize, Ordering::Relaxed);
            self.of(root)
        })
    }

    /// The external window with the keyboard, or the last one that had it while
    /// the host has it. None if it is gone, or if it is the empty desktop.
    pub(super) fn last_front(&self) -> Option<HWND> {
        self.front();
        let window = HWND(self.front.load(Ordering::Relaxed) as *mut _);
        (usable(window) && !DESKTOPS.contains(&class(window).as_str())).then_some(window)
    }

    /// The name of the executable that owns the window, without its extension.
    pub(super) fn application_name(&self, identity: i32) -> Option<String> {
        const FRAME_HOST: &str = "ApplicationFrameHost";
        let window = self.window(identity)?;
        // One host draws the frames of all the Store apps. The content of the
        // frame belongs to the app.
        // SAFETY: FindWindowExW accepts any parent, and the class is static.
        let content =
            unsafe { FindWindowExW(Some(window), None, w!("Windows.UI.Core.CoreWindow"), None) };
        let path = executable(process(content.unwrap_or(window)))?;
        let name = path.file_stem()?.to_str()?;
        (name != FRAME_HOST).then(|| name.to_owned())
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

fn executable(process: u32) -> Option<PathBuf> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the length bounds the write, and the handle is closed here.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let buffer = PWSTR(path.as_mut_ptr());
        let read = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buffer, &raw mut length);
        let _ = CloseHandle(handle);
        read.ok()?;
    }
    let path = path.get(..length as usize)?;
    Some(String::from_utf16_lossy(path).into())
}

pub(super) fn class(window: HWND) -> String {
    let mut buffer = [0u16; 64];
    // SAFETY: the buffer length bounds the write.
    let length = unsafe { GetClassNameW(window, &mut buffer) };
    String::from_utf16_lossy(&buffer[..usize::try_from(length).unwrap_or(0)])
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
    fn an_application_is_named_after_its_executable() {
        let running = std::env::current_exe().unwrap();
        let found = executable(std::process::id()).unwrap();
        assert_eq!(found.file_stem(), running.file_stem());
        assert_eq!(executable(0), None);
        assert_eq!(Identities::default().application_name(-1), None);
    }

    #[test]
    fn identities_are_negative_and_never_name_a_process() {
        for handle in [0x0001_0042, 0x7fff_fffe, 0x1_0000_0042] {
            assert!(identity_of(handle) < 0);
        }
        assert_ne!(identity_of(0x0001_0042), identity_of(0x0001_0044));
    }

    #[test]
    fn the_empty_desktop_is_not_a_window_to_follow() {
        // SAFETY: no arguments. Null in a session without a shell.
        let shell = unsafe { GetShellWindow() };
        if !shell.is_invalid() {
            assert!(DESKTOPS.contains(&class(shell).as_str()));
        }
        assert!(!usable(HWND::default()));
    }
}
