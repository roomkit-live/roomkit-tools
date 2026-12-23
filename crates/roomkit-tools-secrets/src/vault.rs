use crate::SecretValue;
use roomkit_tools_core::ToolError;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fmt, future::Future, pin::Pin, sync::Arc};
use tokio_util::sync::CancellationToken;

const SCHEME: &str = "secret://";
const MAX_ENTRIES: usize = 256;
const MAX_ITEMS: usize = 64;
const MAX_NAME: usize = 64;
const MAX_TEXT: usize = 256;
const MAX_LOCATOR: usize = 1024;
/// The longest value a store can give.
pub(crate) const MAX_VALUE: usize = 64 * 1024;

/// A secret that the person set up, without its value. It is safe to write in a
/// configuration file.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SecretEntry {
    /// The name in `secret://alias/field`: letters, digits, `-`, `_` and `.`.
    pub alias: String,
    /// The [`SecretBackend::name`] of the store that holds it.
    pub backend: String,
    /// Where that store keeps it, for example `op://Private/Portal`. The model
    /// never sees it.
    pub locator: String,
    /// The fields that can be named, for example `password`.
    pub fields: Vec<String>,
    /// The applications where it can be filled in, by their exact name. Empty
    /// means that it cannot be used yet.
    #[serde(default)]
    pub applications: Vec<String>,
    /// What the person calls it.
    #[serde(default)]
    pub label: Option<String>,
}

impl SecretEntry {
    /// The name to show to the person: the label, or else the alias.
    pub fn title(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.alias)
    }

    /// The references that a model can use for this entry, one for each field.
    pub fn references(&self) -> Vec<String> {
        let reference = |field| format!("{SCHEME}{}/{field}", self.alias);
        self.fields.iter().map(reference).collect()
    }

    fn check(&self) -> Result<(), ToolError> {
        if !name(&self.alias) {
            return Err(invalid(
                "A secret alias has 1 to 64 letters, digits, dashes, underscores or dots.",
            ));
        }
        if !distinct(&self.fields, field) || self.fields.is_empty() {
            return Err(invalid("A secret needs 1 to 64 distinct, valid fields."));
        }
        if !distinct(&self.applications, text) || !self.label.as_deref().is_none_or(text) {
            return Err(invalid(
                "A secret has an invalid label or application name, or too many applications.",
            ));
        }
        if self.locator.is_empty()
            || self.locator.len() > MAX_LOCATOR
            || self.locator.chars().any(char::is_control)
        {
            return Err(invalid("A secret has an invalid locator."));
        }
        Ok(())
    }
}

/// A cancellable read of one value.
pub type SecretFuture<'a> =
    Pin<Box<dyn Future<Output = Result<SecretValue, ToolError>> + Send + 'a>>;

/// A store of values, chosen by the host. Its errors can reach the model and a
/// journal: never put a value, a locator or the output of another program in one.
pub trait SecretBackend: fmt::Debug + Send + Sync {
    /// The name that [`SecretEntry::backend`] refers to.
    fn name(&self) -> &str;

    /// Refuse a locator that this store cannot hold, without opening it.
    ///
    /// # Errors
    /// Returns an invalid input error for a malformed locator.
    fn check(&self, locator: &str) -> Result<(), ToolError>;

    /// Read one field. It can wait for the person to unlock the store.
    fn read<'a>(
        &'a self,
        locator: &'a str,
        field: &'a str,
        cancel: &'a CancellationToken,
    ) -> SecretFuture<'a>;
}

/// The secrets of one host, and where each one can be used. It does not change:
/// build another one when the person edits their secrets, and drop this one.
#[derive(Clone, Debug)]
pub struct SecretVault {
    entries: Vec<SecretEntry>,
    backends: Vec<Arc<dyn SecretBackend>>,
}

impl SecretVault {
    /// Check every entry before the first one can be used. Reads no value.
    ///
    /// # Errors
    /// Refuses duplicate names, malformed entries and an entry whose store is
    /// missing.
    pub fn new(
        entries: Vec<SecretEntry>,
        backends: Vec<Arc<dyn SecretBackend>>,
    ) -> Result<Self, ToolError> {
        if entries.len() > MAX_ENTRIES {
            return Err(ToolError::LimitExceeded("Too many secrets.".into()));
        }
        let mut stores = HashSet::new();
        if !backends.iter().all(|backend| stores.insert(backend.name())) {
            return Err(invalid("Two secret stores have the same name."));
        }
        let mut aliases = HashSet::new();
        for entry in &entries {
            entry.check()?;
            if !aliases.insert(entry.alias.as_str()) {
                return Err(invalid("Two secrets have the same alias."));
            }
            store(&backends, entry)?.check(&entry.locator)?;
        }
        drop(stores);
        Ok(Self { entries, backends })
    }

    /// Every secret, usable or not.
    pub fn entries(&self) -> &[SecretEntry] {
        &self.entries
    }

    /// The secret behind a reference, if it can be filled in this application.
    /// Reads no value: ask the person next, then call [`Self::read_for_fill`].
    ///
    /// # Errors
    /// Refuses an unknown reference and an application that the person did not
    /// allow.
    pub fn check_fill(
        &self,
        reference: &str,
        application: &str,
    ) -> Result<&SecretEntry, ToolError> {
        let (entry, _) = self.find(reference)?;
        if entry.applications.iter().any(|name| name == application) {
            Ok(entry)
        } else {
            Err(ToolError::AccessRefused(
                "The person did not allow this secret in the application in front.".into(),
            ))
        }
    }

    /// Check the application again, then read the value.
    ///
    /// # Errors
    /// Returns the refusals of [`Self::check_fill`], and an error if the store
    /// is locked, or does not have the value.
    pub async fn read_for_fill(
        &self,
        reference: &str,
        application: &str,
        cancel: &CancellationToken,
    ) -> Result<SecretValue, ToolError> {
        self.check_fill(reference, application)?;
        let (entry, field) = self.find(reference)?;
        if cancel.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        let read = store(&self.backends, entry)?.read(&entry.locator, field, cancel);
        let value = read.await?;
        check_value(value.expose())?;
        Ok(value)
    }

    fn find<'a>(&self, reference: &'a str) -> Result<(&SecretEntry, &'a str), ToolError> {
        let parts = reference.strip_prefix(SCHEME);
        let (alias, wanted) = parts
            .and_then(|rest| rest.split_once('/'))
            .ok_or_else(|| invalid("Use a secret reference such as secret://alias/field."))?;
        self.entries
            .iter()
            .find(|entry| entry.alias == alias && entry.fields.iter().any(|field| field == wanted))
            .map(|entry| (entry, wanted))
            .ok_or_else(|| invalid("There is no such secret."))
    }
}

fn store<'a>(
    backends: &'a [Arc<dyn SecretBackend>],
    entry: &SecretEntry,
) -> Result<&'a dyn SecretBackend, ToolError> {
    backends
        .iter()
        .map(|backend| &**backend)
        .find(|backend| backend.name() == entry.backend)
        .ok_or_else(|| invalid("A secret names a store that is not available."))
}

#[doc(hidden)]
pub fn check_value(value: &str) -> Result<(), ToolError> {
    if (1..=MAX_VALUE).contains(&value.len()) {
        Ok(())
    } else {
        Err(ToolError::UnsupportedResource(
            "The secret is empty or too long.".into(),
        ))
    }
}

pub(crate) fn invalid(reason: &str) -> ToolError {
    ToolError::InvalidInput(reason.into())
}

fn distinct(values: &[String], valid: fn(&str) -> bool) -> bool {
    let mut seen = HashSet::new();
    values.len() <= MAX_ITEMS && values.iter().all(|v| valid(v) && seen.insert(v))
}

fn name(value: &str) -> bool {
    (1..=MAX_NAME).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

// 1Password names the field of a section `section/field`.
fn field(value: &str) -> bool {
    text(value)
        && !value.contains(['?', '#'])
        && value
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

// Shown to the person in a prompt: no control or direction character.
fn text(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_TEXT
        && !value.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}
