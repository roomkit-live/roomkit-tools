//! The real keychain of the system, with a made-up value.
#![cfg(feature = "keychain")]
#![forbid(unsafe_code)]

use roomkit_tools_core::ToolError;
use roomkit_tools_secrets::{KeychainBackend, SecretBackend, SecretValue};
use tokio_util::sync::CancellationToken;

#[test]
fn a_locator_is_a_plain_name() {
    let keychain = KeychainBackend::new("live.roomkit.tools.test");
    assert!(keychain.check("secret.0a1b").is_ok());
    for locator in ["", "a b", "a/b", "é", &"x".repeat(129)] {
        assert!(keychain.check(locator).is_err());
    }
}

#[tokio::test]
#[ignore = "adds an entry to the keychain of this account, then removes it"]
async fn values_are_kept_replaced_and_forgotten() {
    let keychain = KeychainBackend::new("live.roomkit.tools.test");
    let (place, cancel) = ("temporary", CancellationToken::new());
    let fields = |list: &[(&str, &str)]| {
        let own = |(field, value): &(&str, &str)| ((*field).to_owned(), SecretValue::new(*value));
        list.iter().map(own).collect()
    };
    let read = |field| keychain.read(place, field, &cancel);

    let first = fields(&[("password", "é \"1\"\\ "), ("pin", "0042")]);
    keychain.store(place, first).await.unwrap();
    assert_eq!(read("password").await.unwrap().expose(), "é \"1\"\\ ");
    assert_eq!(read("pin").await.unwrap().expose(), "0042");

    let second = fields(&[("password", "2")]);
    keychain.store(place, second).await.unwrap();
    assert_eq!(read("password").await.unwrap().expose(), "2");
    let missing = read("pin").await;
    assert!(matches!(missing, Err(ToolError::UnsupportedResource(_))));

    keychain.remove(place).await.unwrap();
    let gone = read("password").await;
    assert!(matches!(gone, Err(ToolError::UnsupportedResource(_))));
    keychain.remove(place).await.unwrap();
    for empty in [fields(&[]), fields(&[("password", "")])] {
        assert!(keychain.store(place, empty).await.is_err());
    }
}
