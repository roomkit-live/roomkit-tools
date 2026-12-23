//! What a host can rely on before it gives a secret to an application.
#![forbid(unsafe_code)]

use roomkit_tools_core::ToolError;
use roomkit_tools_secrets::{
    ListSecretsInput, ListSecretsTool, SecretBackend, SecretEntry, SecretFuture, SecretValue,
    SecretVault,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio_util::sync::CancellationToken;

const VALUE: &str = "correct horse battery staple";

#[derive(Debug, Default)]
struct Memory {
    reads: AtomicUsize,
    value: Option<String>,
}

impl SecretBackend for Memory {
    #[expect(
        clippy::unnecessary_literal_bound,
        reason = "the trait borrows the name from the store"
    )]
    fn name(&self) -> &str {
        "memory"
    }
    fn check(&self, locator: &str) -> Result<(), ToolError> {
        if locator.starts_with("item-") {
            Ok(())
        } else {
            Err(ToolError::InvalidInput("Unknown item.".into()))
        }
    }
    fn read<'a>(
        &'a self,
        locator: &'a str,
        field: &'a str,
        _: &'a CancellationToken,
    ) -> SecretFuture<'a> {
        assert_eq!((locator, field), ("item-1", "password"));
        self.reads.fetch_add(1, Ordering::Relaxed);
        let value = self.value.as_deref().unwrap_or(VALUE);
        Box::pin(async move { Ok(SecretValue::new(value)) })
    }
}

fn portal() -> SecretEntry {
    SecretEntry {
        alias: "portal".into(),
        backend: "memory".into(),
        locator: "item-1".into(),
        fields: vec!["password".into()],
        applications: vec!["Browser".into()],
        label: Some("Client portal".into()),
    }
}

fn vault(store: &Arc<Memory>, entries: Vec<SecretEntry>) -> Result<SecretVault, ToolError> {
    SecretVault::new(entries, vec![Arc::<Memory>::clone(store)])
}

#[tokio::test]
async fn a_value_is_read_only_for_an_application_that_the_person_allowed() {
    let store = Arc::new(Memory::default());
    let locked = SecretEntry {
        alias: "bank".into(),
        applications: Vec::new(),
        ..portal()
    };
    let vault = vault(&store, vec![portal(), locked]).unwrap();
    let cancel = CancellationToken::new();
    for (reference, application) in [
        ("secret://portal/password", "browser"),
        ("secret://portal/password", "Browser "),
        ("secret://portal/password", ""),
        ("secret://bank/password", "Browser"),
        ("secret://bank/password", ""),
    ] {
        let refused = vault.read_for_fill(reference, application, &cancel).await;
        assert!(matches!(refused, Err(ToolError::AccessRefused(_))));
    }
    for reference in [
        "secret://portal/pin",
        "secret://portal",
        "secret://portal/password/",
        "secret://portal/password?x",
        "secret:/portal/password",
        "SECRET://portal/password",
        "portal/password",
        "",
    ] {
        let refused = vault.read_for_fill(reference, "Browser", &cancel).await;
        assert!(
            matches!(refused, Err(ToolError::InvalidInput(_))),
            "{reference}"
        );
    }
    assert_eq!(store.reads.load(Ordering::Relaxed), 0, "nothing was read");

    let entry = vault.check_fill("secret://portal/password", "Browser");
    assert_eq!(entry.unwrap().title(), "Client portal");
    assert_eq!(
        store.reads.load(Ordering::Relaxed),
        0,
        "a check reads nothing"
    );
    let read = vault.read_for_fill("secret://portal/password", "Browser", &cancel);
    assert_eq!(read.await.unwrap().expose(), VALUE);

    cancel.cancel();
    let read = vault.read_for_fill("secret://portal/password", "Browser", &cancel);
    assert!(matches!(read.await, Err(ToolError::Cancelled)));
    assert_eq!(store.reads.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn an_empty_or_a_huge_value_is_not_delivered() {
    for value in [String::new(), "x".repeat(64 * 1024 + 1)] {
        let store = Arc::new(Memory {
            value: Some(value),
            ..Memory::default()
        });
        let vault = vault(&store, vec![portal()]).unwrap();
        let cancel = CancellationToken::new();
        let read = vault.read_for_fill("secret://portal/password", "Browser", &cancel);
        assert!(matches!(read.await, Err(ToolError::UnsupportedResource(_))));
    }
}

#[tokio::test]
async fn neither_the_list_nor_a_debug_text_holds_a_value_or_its_place() {
    let store = Arc::new(Memory::default());
    let vault = vault(&store, vec![portal()]).unwrap();
    let cancel = CancellationToken::new();
    let read = vault.read_for_fill("secret://portal/password", "Browser", &cancel);
    let value = read.await.unwrap();
    assert_eq!(format!("{value:?}"), "SecretValue(hidden)");

    let tool = ListSecretsTool::new(vault);
    let listed = tool.list_secrets(ListSecretsInput {}, &cancel).await;
    let listed = listed.unwrap();
    assert_eq!(
        listed.text,
        r#"{"secrets":[{"title":"Client portal","references":["secret://portal/password"],"applications":["Browser"]}]}"#
    );
    let schema = ListSecretsTool::definition().input_schema;
    assert_eq!(schema["additionalProperties"], false);
}

#[test]
fn a_broken_entry_refuses_the_whole_vault() {
    let store = Arc::new(Memory::default());
    let with = |change: fn(&mut SecretEntry)| {
        let mut entry = portal();
        change(&mut entry);
        vault(&store, vec![entry])
    };
    assert!(with(|_| ()).is_ok());
    let broken: [fn(&mut SecretEntry); 12] = [
        |e| e.alias = String::new(),
        |e| e.alias = "a/b".into(),
        |e| e.alias = "x".repeat(65),
        |e| e.fields.clear(),
        |e| e.fields = vec!["password".into(), "password".into()],
        |e| e.fields = vec!["../password".into()],
        |e| e.fields = vec!["password?x".into()],
        |e| e.label = Some("Bank\u{202e}".into()),
        |e| e.applications = vec!["Browser".into(), "Browser".into()],
        |e| e.applications = vec![" ".into()],
        |e| e.backend = "other".into(),
        |e| e.locator = "elsewhere".into(),
    ];
    for (index, change) in broken.into_iter().enumerate() {
        assert!(with(change).is_err(), "case {index}");
    }
    assert!(
        vault(&store, vec![portal(), portal()]).is_err(),
        "same alias"
    );
    let twice = SecretVault::new(vec![], vec![Arc::<Memory>::clone(&store), store]);
    assert!(twice.is_err(), "same store name");
}

#[test]
fn an_entry_is_read_back_from_a_configuration_file() {
    let text = serde_json::to_string(&portal()).unwrap();
    assert_eq!(
        serde_json::from_str::<SecretEntry>(&text).unwrap(),
        portal()
    );
    let short = r#"{"alias":"a","backend":"memory","locator":"item-1","fields":["password"]}"#;
    let entry: SecretEntry = serde_json::from_str(short).unwrap();
    assert!(
        entry.applications.is_empty(),
        "nothing is allowed by default"
    );
    // A field that this version does not know could be a restriction.
    let newer = short.replace(r#""alias""#, r#""only_at_work":true,"alias""#);
    assert!(serde_json::from_str::<SecretEntry>(&newer).is_err());
}
