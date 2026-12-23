//! The `op` program is replaced by a script: no test reaches a real account.
#![cfg(all(unix, feature = "one-password"))]
#![forbid(unsafe_code)]

use roomkit_tools_core::ToolError;
use roomkit_tools_secrets::{OnePasswordBackend, OnePasswordConfig, SecretBackend};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

const ITEM: &str = "op://Private/Portal";

#[expect(clippy::unwrap_used, reason = "a fixture must be created successfully")]
fn backend(home: &Path, script: &str, timeout: f64) -> OnePasswordBackend {
    let program = home.join("op");
    fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    OnePasswordBackend::new(OnePasswordConfig {
        program,
        timeout,
        account: Some("work".into()),
        ..OnePasswordConfig::default()
    })
    .unwrap()
}

#[tokio::test]
async fn a_field_is_read_with_its_own_spaces_and_line_breaks() {
    let home = tempfile::tempdir().unwrap();
    let args = home.path().join("args");
    let script = format!(
        "printf '%s\\n' \"$@\" > '{}'; echo private >&2; printf ' p\\303\\251 \\n'",
        args.display()
    );
    let op = backend(home.path(), &script, 10.0);
    let value = op.read(ITEM, "password", &CancellationToken::new()).await;
    assert_eq!(value.unwrap().expose(), " pé \n");
    assert_eq!(
        fs::read_to_string(args).unwrap(),
        "--account\nwork\nread\n--no-newline\nop://Private/Portal/password\n"
    );
}

#[tokio::test]
async fn a_failure_never_repeats_what_the_program_said() {
    let home = tempfile::tempdir().unwrap();
    for script in [
        "echo private >&2; echo private; exit 1",
        "printf 'private\\377'",
        "yes private | head -c 70000",
    ] {
        let op = backend(home.path(), script, 10.0);
        let read = op.read(ITEM, "password", &CancellationToken::new()).await;
        let error = read.unwrap_err();
        assert!(!format!("{error} {error:?}").contains("private"), "{error}");
    }
}

#[tokio::test]
async fn a_locked_store_does_not_wait_forever() {
    let home = tempfile::tempdir().unwrap();
    let op = backend(home.path(), "exec sleep 30", 1.0);
    let start = Instant::now();
    let read = op.read(ITEM, "password", &CancellationToken::new()).await;
    assert!(matches!(read, Err(ToolError::LimitExceeded(_))));

    let cancel = CancellationToken::new();
    let stop = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        cancel.cancel();
    };
    let (read, ()) = tokio::join!(op.read(ITEM, "password", &cancel), stop);
    assert!(matches!(read, Err(ToolError::Cancelled)));
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_locator_is_one_item_and_never_an_option() {
    let op = OnePasswordBackend::new(OnePasswordConfig::default()).unwrap();
    assert!(op.check(ITEM).is_ok());
    for locator in [
        "op://Private",
        "op://Private/",
        "op://Private/Portal/password",
        "op://Private/Portal?attribute=otp",
        "--help",
        "Private/Portal",
    ] {
        assert!(op.check(locator).is_err(), "{locator}");
    }
    for account in ["", "--debug", "a\nb"] {
        let config = OnePasswordConfig {
            account: Some(account.into()),
            ..OnePasswordConfig::default()
        };
        assert!(OnePasswordBackend::new(config).is_err());
    }
    for timeout in [0.0, -1.0, f64::NAN, f64::INFINITY, 601.0] {
        let config = OnePasswordConfig {
            timeout,
            ..OnePasswordConfig::default()
        };
        assert!(OnePasswordBackend::new(config).is_err());
    }
}
