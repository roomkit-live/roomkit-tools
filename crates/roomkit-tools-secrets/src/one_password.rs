//! 1Password through its `op` program. The person signs in and unlocks it there:
//! this crate never sees an account password.
use crate::{SecretBackend, SecretFuture, SecretValue, vault::MAX_VALUE, vault::invalid};
use roomkit_tools_core::ToolError;
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

const SCHEME: &str = "op://";

/// How to reach 1Password.
#[derive(Clone, Debug)]
pub struct OnePasswordConfig {
    /// The store name that the entries use. Register one backend for each
    /// account, each with its own name.
    pub name: String,
    /// The `op` program. An application that the desktop starts often has a
    /// short `PATH`: give an absolute path there.
    pub program: PathBuf,
    /// The account to read, when several are signed in.
    pub account: Option<String>,
    /// Seconds that the person has to unlock 1Password.
    pub timeout: f64,
}

impl Default for OnePasswordConfig {
    fn default() -> Self {
        Self {
            name: "1password".into(),
            program: "op".into(),
            account: None,
            timeout: 60.0,
        }
    }
}

/// Read items of 1Password. An entry's locator is `op://vault/item`.
#[derive(Clone, Debug)]
pub struct OnePasswordBackend {
    config: OnePasswordConfig,
    timeout: Duration,
}

impl OnePasswordBackend {
    /// Runs nothing yet.
    ///
    /// # Errors
    /// Refuses a malformed account and a timeout outside 1 to 600 seconds.
    pub fn new(config: OnePasswordConfig) -> Result<Self, ToolError> {
        if !config.account.as_deref().is_none_or(argument) {
            return Err(invalid("Invalid 1Password account."));
        }
        if !(1.0..=600.0).contains(&config.timeout) {
            return Err(invalid("The 1Password timeout is 1 to 600 seconds."));
        }
        let timeout = Duration::from_secs_f64(config.timeout);
        Ok(Self { config, timeout })
    }

    async fn run(&self, reference: &str) -> Result<SecretValue, ToolError> {
        let mut command = Command::new(&self.config.program);
        if let Some(account) = &self.config.account {
            command.args(["--account", account]);
        }
        // What `op` says about a failure can name the item: it is discarded.
        command
            .args(["read", "--no-newline", reference])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|source| ToolError::Io {
            operation: "start the 1Password command line program",
            source,
        })?;
        let failed = |source| ToolError::Io {
            operation: "read from 1Password",
            source,
        };
        let output = child.stdout.take().ok_or_else(refused)?;
        // Room for the longest value, so that no copy is left by a reallocation.
        let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_VALUE + 1));
        let mut output = output.take(MAX_VALUE as u64 + 1);
        while output.read_buf(&mut *bytes).await.map_err(failed)? > 0 {}
        if bytes.len() > MAX_VALUE {
            return Err(ToolError::LimitExceeded("The secret is too long.".into()));
        }
        if !child.wait().await.map_err(failed)?.success() {
            return Err(refused());
        }
        std::str::from_utf8(&bytes)
            .map(SecretValue::new)
            .map_err(|_| ToolError::UnsupportedResource("The secret is not a text.".into()))
    }
}

fn refused() -> ToolError {
    ToolError::AccessRefused(
        "1Password did not give the secret. Unlock it, and check the item and its field.".into(),
    )
}

// Never read as an option of `op`.
fn argument(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.starts_with('-')
        && !value.chars().any(char::is_control)
}

impl SecretBackend for OnePasswordBackend {
    fn name(&self) -> &str {
        &self.config.name
    }

    fn check(&self, locator: &str) -> Result<(), ToolError> {
        let item = locator.strip_prefix(SCHEME).map(|path| path.split('/'));
        let valid = item.is_some_and(|parts| {
            let parts: Vec<_> = parts.collect();
            parts.len() == 2 && parts.iter().all(|part| !part.trim().is_empty())
        });
        if valid && !locator.contains(['?', '#']) {
            Ok(())
        } else {
            Err(invalid("A 1Password locator is op://vault/item."))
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
            let reference = format!("{locator}/{field}");
            // Dropping the read stops `op`, with its unlock request.
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(ToolError::Cancelled),
                read = tokio::time::timeout(self.timeout, self.run(&reference)) => {
                    read.map_err(|_| ToolError::LimitExceeded(
                        "1Password was not unlocked in time.".into(),
                    ))?
                }
            }
        })
    }
}
