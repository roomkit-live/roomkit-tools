//! Supervised control of the desktop that the user is looking at.
//!
//! A host shows a frame to a model, decides which gesture to allow and sends
//! it here. [`ForegroundBackend`] is the contract. [`LocalForeground`] is its
//! implementation for the current system:
//!
//! | System | Backend | Input | Capture | Inspection |
//! | --- | --- | --- | --- | --- |
//! | macOS | `CuaForeground` | embedded Cua Driver | ScreenCaptureKit | Accessibility |
//! | Linux | `PortalForeground` | XDG RemoteDesktop portal | PipeWire | AT-SPI |
//! | Windows | `Win32Foreground` | `SendInput` | GDI | UI Automation |
//!
//! The backend checks what only the system knows: the foreground application,
//! local input and held keys. Consent, approval rules and messages belong to
//! the host. No tool is registered and nothing listens for remote requests.
#![deny(unsafe_code)]
#![warn(missing_docs)]

mod backend;
mod error;
mod frame;
mod host;
mod secret;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
mod typing;

pub use backend::{
    Access, AppId, Capability, ForegroundBackend, NextKey, Ongoing, Permit, Point, Travel,
};
pub use error::{Error, Result};
pub use frame::{DesktopWindow, DisplayArea, Frame, FrameReader, Labels, Surfaces};
pub use host::{Host, Log};
pub use raw_window_handle;
pub use roomkit_tools_cua::{gestures, stroke};
pub use secret::Filling;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{CuaForeground, CuaForeground as LocalForeground};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{PortalForeground, PortalForeground as LocalForeground};

#[cfg(target_os = "windows")]
#[allow(unsafe_code, reason = "Win32 and COM are only reachable through FFI")]
mod windows;
// `self::` keeps the module distinct from the `windows` crate.
#[cfg(target_os = "windows")]
pub use self::windows::{Win32Foreground, Win32Foreground as LocalForeground};

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod unsupported;
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub use unsupported::{NoForeground, NoForeground as LocalForeground};

/// Whether [`LocalForeground`] can control the desktop of this system.
pub const SUPPORTED: bool = cfg!(any(
    target_os = "macos",
    target_os = "linux",
    target_os = "windows"
));
