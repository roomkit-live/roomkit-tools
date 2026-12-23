# Secrets

An agent can use a password without knowing it. The model names it with a
reference such as `secret://portal/password`. The host decides where that secret
can be used, asks the person, then reads the value and delivers it itself. No
tool takes or returns a value.

| Part | Role |
| --- | --- |
| `SecretEntry` | A secret that the person set up: alias, store, locator, fields, label and allowed applications. It has no value, so a host can write it in its settings |
| `SecretBackend` | A store of values. `KeychainBackend` and `OnePasswordBackend` are provided. A host can add its own |
| `SecretVault` | The entries and stores of one host. It checks a reference and an application before it reads anything |
| `list_secrets` | Tells the model which references it can name, with their labels and applications |

## Fill in a password

1. The model names a reference. Offer `list_secrets`, or give the references to
   `fill_secret` of the [Cua adapter](../adapters/cua/README.md), whose schema
   then accepts nothing else.
2. `check_fill` refuses an unknown reference and an application that the person
   did not allow. It opens no store.
3. Ask the person. Show the entry's title and the application.
4. `read_for_fill` checks again, then reads the value. The keychain or 1Password
   can ask the person to unlock it.
5. Type the value only into a field that hides it. In Rust, `Filling` of the
   [foreground adapter](../adapters/foreground/README.md) checks this before each
   part of the text.

An entry without an application cannot be used yet.

## Python

```python
from roomkit_tools import ListSecrets, ListSecretsTool
from roomkit_tools.secrets import (
    KeychainBackend,
    OnePasswordBackend,
    SecretEntry,
    SecretValue,
    SecretVault,
)

keychain = KeychainBackend("com.example.assistant")
# In the host's settings, never from a model.
await keychain.store("portal", {"password": SecretValue(typed_by_the_person)})

vault = SecretVault(
    [
        SecretEntry(
            "portal",
            "keychain",
            "portal",
            fields=["password"],
            applications=["Firefox"],
            label="Client portal",
        ),
        SecretEntry(
            "mail",
            "1password",
            "op://Private/Mail",
            fields=["password"],
            applications=["Thunderbird"],
        ),
    ],
    [keychain, OnePasswordBackend()],
)
adapter = ListSecrets(ListSecretsTool(vault))

entry = vault.check_fill("secret://portal/password", "Firefox")
if await ask_the_person(f"Fill in {entry.title()} in Firefox?"):
    value = await vault.read_for_fill("secret://portal/password", "Firefox")
    await deliver(value.expose())
```

Python cannot clear a string from memory. Keep the value short-lived, and prefer
the Rust crate for a host that handles many secrets.

## Rust

Both stores are optional features: `keychain` and `one-password`.

```rust
use roomkit_tools_secrets::{KeychainBackend, SecretEntry, SecretVault};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

let entry = SecretEntry {
    alias: "portal".into(),
    backend: "keychain".into(),
    locator: "portal".into(),
    fields: vec!["password".into()],
    applications: vec!["Firefox".into()],
    label: Some("Client portal".into()),
};
let keychain = Arc::new(KeychainBackend::new("com.example.assistant"));
let vault = SecretVault::new(vec![entry], vec![keychain])?;

let reference = "secret://portal/password";
let entry = vault.check_fill(reference, "Firefox")?;
if ask_the_person(entry.title(), "Firefox").await {
    let value = vault
        .read_for_fill(reference, "Firefox", &CancellationToken::new())
        .await?;
    deliver(value.expose());
}
```

A `SecretValue` cannot be printed, copied or serialized, and its memory is
cleared when it is dropped.

## Stores

- **Keychain.** The macOS Keychain, the Windows Credential Manager or the Secret
  Service on Linux. One item holds all the fields of an entry. Windows limits an
  item to 2560 bytes.
- **1Password.** Runs `op read` with the `op` program that the person installed.
  The locator is `op://vault/item`. The error output of `op` is dropped, and the
  program stops when the call is cancelled. Give an absolute program path to an
  application that the desktop starts, and one named backend for each account.
- **Your own.** Implement `SecretBackend`. Its errors can reach the model and a
  journal: never put a value, a locator or the output of another program in one.

## What this does not protect

- The model and its provider receive the aliases, labels, field names and
  application names. Choose them accordingly.
- An application's name does not prove which application it is, and a browser's
  name says nothing about the site in front. Ask the person each time.
- The application that receives a secret can show it, and a later screen capture
  could then contain it.
