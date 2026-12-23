//! The keychain of the system, through keyring-core's native stores.
use crate::{SecretBackend, SecretFuture, SecretValue, vault::MAX_VALUE, vault::invalid};
use keyring_core::{CredentialStore, Entry, Error};
use roomkit_tools_core::ToolError;
use std::{collections::BTreeMap, sync::Arc};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

const NAME: &str = "keychain";
// A field name and its quoting add little to the values themselves.
const MAX_STORED: usize = 4 * MAX_VALUE;

/// Values in the macOS Keychain, the Windows Credential Manager or the Secret
/// Service. An entry's locator is the account name inside `service`, and holds
/// all the fields of that entry.
#[derive(Clone, Debug)]
pub struct KeychainBackend {
    service: String,
}

type Fields = BTreeMap<String, Zeroizing<String>>;

impl KeychainBackend {
    /// `service` separates the values of one application from the others.
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    /// Save every field of an entry, in place of what the locator held. For the
    /// host's settings, never for a model.
    ///
    /// # Errors
    /// Refuses a malformed locator, an empty or a too long value, and a keychain
    /// that is locked or missing.
    pub async fn store(
        &self,
        locator: &str,
        values: BTreeMap<String, SecretValue>,
    ) -> Result<(), ToolError> {
        self.check(locator)?;
        let valid = |value: &SecretValue| (1..=MAX_VALUE).contains(&value.expose().len());
        if values.is_empty() || !values.values().all(valid) {
            return Err(invalid("A secret needs a value of at most 64 KiB."));
        }
        let fields: BTreeMap<_, _> = values.iter().map(|(k, v)| (k, v.expose())).collect();
        let text = serde_json::to_string(&fields).map(Zeroizing::new);
        let text = text.map_err(|_| unreadable())?;
        if text.len() > MAX_STORED {
            return Err(ToolError::LimitExceeded("The secret is too long.".into()));
        }
        self.blocking(locator, move |entry| entry.set_password(&text))
            .await
    }

    /// Forget the entry's values. One that does not exist is no failure.
    ///
    /// # Errors
    /// Refuses a malformed locator, and a keychain that is locked or missing.
    pub async fn remove(&self, locator: &str) -> Result<(), ToolError> {
        self.check(locator)?;
        self.blocking(locator, |entry| match entry.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => match entry.get_password() {
                // Some stores report no failure. Only an absent value is gone.
                Err(Error::NoEntry) => Ok(()),
                Ok(left) => {
                    drop(Zeroizing::new(left));
                    Err(Error::NoStorageAccess("the value is still there".into()))
                }
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        })
        .await
    }

    // The keychain blocks, and can wait for the person to allow the access.
    async fn blocking<T: Send + 'static>(
        &self,
        locator: &str,
        job: impl FnOnce(&Entry) -> keyring_core::Result<T> + Send + 'static,
    ) -> Result<T, ToolError> {
        let (service, account) = (self.service.clone(), locator.to_owned());
        let done = tokio::task::spawn_blocking(move || {
            // A store made for this call: keyring-core's default one belongs to
            // the process, and another crate could replace it.
            job(&Entry::new_in_store(&native()?, &service, &account)?)
        });
        done.await.map_err(|_| unreadable())?.map_err(|error| {
            // Any other error can hold the value or the account.
            if matches!(error, Error::NoEntry) {
                ToolError::UnsupportedResource(
                    "The keychain does not have this secret. Save it again.".into(),
                )
            } else {
                unreadable()
            }
        })
    }
}

fn unreadable() -> ToolError {
    ToolError::AccessRefused(
        "The keychain did not give access to the secret. Unlock it and try again.".into(),
    )
}

fn native() -> keyring_core::Result<Arc<CredentialStore>> {
    #[cfg(target_os = "macos")]
    return Ok(apple_native_keyring_store::keychain::Store::new()?);
    #[cfg(windows)]
    return Ok(windows_native_keyring_store::Store::new()?);
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd"))]
    return Ok(zbus_secret_service_keyring_store::Store::new()?);
    #[cfg(not(any(
        target_os = "macos",
        windows,
        target_os = "linux",
        target_os = "freebsd",
        target_os = "openbsd"
    )))]
    Err(Error::NotSupportedByStore("no keychain".into()))
}

impl SecretBackend for KeychainBackend {
    fn name(&self) -> &str {
        NAME
    }

    fn check(&self, locator: &str) -> Result<(), ToolError> {
        let valid = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        if (1..=128).contains(&locator.len()) && locator.chars().all(valid) {
            Ok(())
        } else {
            Err(invalid(
                "A keychain locator has 1 to 128 letters, digits, dashes, underscores or dots.",
            ))
        }
    }

    fn read<'a>(
        &'a self,
        locator: &'a str,
        field: &'a str,
        cancel: &'a CancellationToken,
    ) -> SecretFuture<'a> {
        Box::pin(async move {
            self.check(locator)?;
            let read = self.blocking(locator, |entry| entry.get_password().map(Zeroizing::new));
            let text = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(ToolError::Cancelled),
                text = read => text?,
            };
            let mut fields: Fields = serde_json::from_str(&text).map_err(|_| unreadable())?;
            let value = fields.remove(field).ok_or_else(|| {
                ToolError::UnsupportedResource(
                    "The keychain does not have this field. Save the secret again.".into(),
                )
            })?;
            Ok(SecretValue::new(value.as_str()))
        })
    }
}
