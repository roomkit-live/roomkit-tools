//! What is safe to log from the errors of the desktop services. Their text can
//! quote a path, an address or what the other side wrote.
use crate::{Error, Host};
use std::{fmt::Display, io};

pub(super) trait Cause {
    fn cause(&self) -> String;
}

impl Host {
    /// For `map_err`: log the cause of `step`, then keep the error to return.
    pub(super) fn logged<E: Cause>(
        &self,
        step: impl Display,
        error: Error,
    ) -> impl FnOnce(E) -> Error {
        move |cause| self.failed(step, cause.cause(), error)
    }
}

// The name of a variant. Its fields can hold a path or an address.
fn variant(error: &impl std::fmt::Debug) -> String {
    format!("{error:?}")
        .chars()
        .take_while(|c| c.is_alphanumeric())
        .collect()
}

impl Cause for tokio::time::error::Elapsed {
    fn cause(&self) -> String {
        "timeout".into()
    }
}

// The text of a wrapped error can include the path.
impl Cause for io::Error {
    fn cause(&self) -> String {
        match self.raw_os_error() {
            Some(code) => format!("{:?}, os error {code}", self.kind()),
            None => format!("{:?}", self.kind()),
        }
    }
}

impl Cause for zbus::Error {
    fn cause(&self) -> String {
        match self {
            // The description that follows the name comes from the other side.
            Self::MethodError(name, ..) => name.to_string(),
            Self::FDO(error) => zbus::DBusError::name(&**error).to_string(),
            Self::InputOutput(error) | Self::Connection(error, _) => error.cause(),
            other => variant(other),
        }
    }
}

impl Cause for pipewire::stream::StreamState {
    fn cause(&self) -> String {
        format!("stream {}", variant(self))
    }
}

impl Cause for pipewire::Error {
    fn cause(&self) -> String {
        self.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desktop_refusal_keeps_its_name_only() {
        let refused = zbus::Error::from(zbus::fdo::Error::AccessDenied("private-text".into()));
        assert_eq!(refused.cause(), "org.freedesktop.DBus.Error.AccessDenied");
        assert_eq!(
            zbus::Error::Handshake("private-text".into()).cause(),
            "Handshake"
        );
        let address = "unix:path=/private-name".try_into().unwrap();
        let refused = io::Error::from(io::ErrorKind::ConnectionRefused);
        let unreachable = zbus::Error::Connection(refused.into(), address);
        assert!(unreachable.to_string().contains("private-name"));
        assert_eq!(unreachable.cause(), "ConnectionRefused");
        let lost = pipewire::stream::StreamState::Error("private-text".into());
        assert_eq!(lost.cause(), "stream Error");
    }
}
