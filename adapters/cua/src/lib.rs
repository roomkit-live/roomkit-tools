//! Strict, portable gesture proposals and supervised in-process delivery on macOS.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod gestures;
pub mod stroke;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{DRIVER, Drawing, TextInput, begin};
