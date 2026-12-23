//! Secret references that an agent can use without reading their values.
//!
//! A model names a password with a reference such as
//! `secret://portal/password`. A [`SecretVault`] holds the entries that the
//! person set up, where each one can be used, and the stores that keep the
//! values. The host asks the vault whether a use is allowed, asks the person,
//! then reads the value and delivers it itself. No tool returns a value.
//!
//! This protects against a model that is wrong or misled by what it reads. It
//! does not protect against a program that runs as the same user.
#![forbid(unsafe_code)]

#[cfg(feature = "keychain")]
mod keychain;
#[cfg(feature = "one-password")]
mod one_password;
mod value;
mod vault;

#[cfg(feature = "keychain")]
pub use keychain::KeychainBackend;
#[cfg(feature = "one-password")]
pub use one_password::{OnePasswordBackend, OnePasswordConfig};
pub use value::SecretValue;
pub use vault::{SecretBackend, SecretEntry, SecretFuture, SecretVault, check_value};

use roomkit_tools_core::{Definition, Output, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

/// `list_secrets` takes no argument.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListSecretsInput {}

/// One secret, as the model sees it.
#[derive(Clone, Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct SecretRow {
    /// What the person calls it.
    pub title: String,
    /// One reference for each field.
    pub references: Vec<String>,
    /// The applications where it can be filled in. Empty if the person has not
    /// allowed any.
    pub applications: Vec<String>,
}

/// The secrets that the person set up, without any value.
#[derive(Clone, Debug, Serialize, JsonSchema, PartialEq, Eq)]
pub struct ListSecretsResult {
    /// Up to 256 secrets.
    pub secrets: Vec<SecretRow>,
}

/// Tell a model which secrets it can name. Never reads a value.
#[derive(Clone, Debug)]
pub struct ListSecretsTool {
    vault: SecretVault,
}

impl ListSecretsTool {
    /// List the secrets of one vault.
    pub fn new(vault: SecretVault) -> Self {
        Self { vault }
    }

    /// Public tool schemas and usage.
    pub fn definition() -> Definition {
        Definition::new::<ListSecretsInput, ListSecretsResult>(
            "list_secrets",
            "List the passwords and other secrets that the person allows you to use, by reference. Never contains a value. Pass a reference such as secret://portal/password to a tool that accepts one. Never ask the person for a secret, and never type one or a reference as text. A secret without an application cannot be used yet: tell the person.",
        )
    }

    /// List the references.
    ///
    /// # Errors
    /// Returns an error if the call was cancelled.
    pub fn list_secrets(
        &self,
        _input: ListSecretsInput,
        cancel: &CancellationToken,
    ) -> impl Future<Output = Result<Output<ListSecretsResult>, ToolError>> + Send + use<> {
        std::future::ready(if cancel.is_cancelled() {
            Err(ToolError::Cancelled)
        } else {
            render_secrets(&self.vault)
        })
    }
}

#[doc(hidden)]
pub fn render_secrets(vault: &SecretVault) -> Result<Output<ListSecretsResult>, ToolError> {
    let row = |entry: &SecretEntry| SecretRow {
        title: entry.title().to_owned(),
        references: entry.references(),
        applications: entry.applications.clone(),
    };
    let data = ListSecretsResult {
        secrets: vault.entries().iter().map(row).collect(),
    };
    let text = serde_json::to_string(&data)
        .map_err(|_| ToolError::UnsupportedResource("Unable to list the secrets.".into()))?;
    Ok(Output::new(data, text))
}
