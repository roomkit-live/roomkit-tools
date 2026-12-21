use super::{invalid, malformed, output};
use roomkit_tools_core::{Definition, Output, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const SCRIPT: &str = include_str!("mail.js");
const LIST: &str = "apple_mail_list_messages";
const GET: &str = "apple_mail_get_message";

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ListMessages {
    #[serde(default = "max_messages")]
    #[schemars(range(min = 1, max = 20))]
    limit: u8,
}

fn max_messages() -> u8 {
    20
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct GetMessage {
    message_id: String,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct Header {
    id: String,
    sender: String,
    subject: String,
    received: String,
    read: bool,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct Inbox {
    result: Vec<Header>,
    more_available: bool,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct Message {
    id: String,
    body: String,
    truncated: bool,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct MessageText {
    result: Message,
}

/// A read-only view of the combined Inbox on one Mac. Create a new instance
/// per conversation. Only IDs returned by this session can be read.
#[derive(Clone, Default)]
pub struct AppleMail {
    listed: Arc<Mutex<HashSet<String>>>,
}

impl std::fmt::Debug for AppleMail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppleMail").finish_non_exhaustive()
    }
}

impl AppleMail {
    /// Start without launching Mail or requesting automation permission.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the operating system supports this backend.
    pub fn is_available(&self) -> bool {
        cfg!(target_os = "macos")
    }

    /// Read-only operations for this session.
    pub fn definitions(&self) -> Vec<Definition> {
        vec![
            Definition::new::<ListMessages, Inbox>(
                LIST,
                "List up to 20 message headers in Apple Mail's combined Inbox on this Mac.",
            ),
            Definition::new::<GetMessage, MessageText>(
                GET,
                "Read text from an Apple Mail Inbox message listed in this conversation.",
            ),
        ]
    }

    /// Check Inbox access without returning message data.
    /// # Errors
    /// Fails on denied access, missing accounts, timeout or cancellation.
    pub async fn probe(&self, cancel: &CancellationToken) -> Result<(), ToolError> {
        self.run(SCRIPT, None, cancel).await.map(|_| ())
    }

    /// Read headers or a listed message.
    /// # Errors
    /// Rejects unlisted messages, invalid input and unavailable Mail.
    pub async fn call(
        &self,
        name: &str,
        arguments: Value,
        cancel: &CancellationToken,
    ) -> Result<Output<Value>, ToolError> {
        self.run(SCRIPT, Some((name, arguments)), cancel).await
    }

    async fn run(
        &self,
        script: &str,
        call: Option<(&str, Value)>,
        cancel: &CancellationToken,
    ) -> Result<Output<Value>, ToolError> {
        let (action, argument) = match call {
            None => ("test", String::new()),
            Some((LIST, args)) => {
                let ListMessages { limit } = serde_json::from_value(args)
                    .map_err(|_| invalid("Request between 1 and 20 messages."))?;
                if !(1..=20).contains(&limit) {
                    return Err(invalid("Request between 1 and 20 messages."));
                }
                ("list", limit.to_string())
            }
            Some((GET, args)) => {
                let GetMessage { message_id } =
                    serde_json::from_value(args).map_err(|_| invalid("Expected a message ID."))?;
                if !self
                    .listed
                    .lock()
                    .map_err(|_| malformed())?
                    .contains(&message_id)
                {
                    return Err(ToolError::AccessRefused(
                        "Use a message ID from the Apple Mail Inbox listing.".into(),
                    ));
                }
                ("get", message_id)
            }
            _ => return Err(invalid("Unknown Apple Mail tool.")),
        };
        if !self.is_available() {
            return Err(ToolError::UnsupportedResource(
                "Apple Mail requires macOS.".into(),
            ));
        }
        let mut cmd = Command::new("/usr/bin/osascript");
        cmd.args(["-l", "JavaScript", "-e", script, action, &argument])
            .kill_on_drop(true);
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(ToolError::Cancelled),
            result = tokio::time::timeout(Duration::from_secs(20),cmd.output()) => result
                .map_err(|_| ToolError::LimitExceeded("Mail timed out. Check for a macOS permission prompt and try again.".into()))?
                .map_err(|source|ToolError::Io{operation:"open Apple Mail",source})?,
        };
        if !result.status.success() {
            let message = if String::from_utf8_lossy(&result.stderr).contains("-1743") {
                "Allow Mail in System Settings → Privacy & Security → Automation."
            } else if action == "get" {
                "Could not read this message. List the Inbox again."
            } else {
                "Could not read the Inbox. Open Mail and check Automation permissions."
            };
            return Err(ToolError::AccessRefused(message.into()));
        }
        let data: Value = serde_json::from_slice(&result.stdout).map_err(|_| malformed())?;
        match data.get("error").and_then(Value::as_str) {
            Some("accounts") => {
                return Err(ToolError::AccessRefused(
                    "Set up an account in Apple Mail on this Mac first.".into(),
                ));
            }
            Some("missing") => {
                return Err(invalid(
                    "This message is unavailable. List the Inbox again.",
                ));
            }
            Some(_) => return Err(malformed()),
            None => {}
        }
        match action {
            "list" => {
                let inbox: Inbox = serde_json::from_value(data).map_err(|_| malformed())?;
                let result = output(serde_json::to_value(&inbox).map_err(|_| malformed())?)?;
                let mut listed = self.listed.lock().map_err(|_| malformed())?;
                for header in inbox.result {
                    let id = header.id;
                    if (1..=16).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()) {
                        listed.insert(id);
                    }
                }
                Ok(result)
            }
            "get" => {
                let text: MessageText = serde_json::from_value(data).map_err(|_| malformed())?;
                if text.result.id != argument {
                    return Err(malformed());
                }
                output(serde_json::to_value(text).map_err(|_| malformed())?)
            }
            "test" if data.get("ok") == Some(&Value::Bool(true)) => output(data),
            _ => Err(malformed()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn invalid_arguments_fail_before_automation() {
        let mail = AppleMail::new();
        let token = CancellationToken::new();
        for args in [
            json!({"limit":0}),
            json!({"limit":21}),
            json!({"limit":true}),
            json!({"command":"send"}),
        ] {
            assert!(matches!(
                mail.run("", Some((LIST, args)), &token).await,
                Err(ToolError::InvalidInput(_))
            ));
        }
        let error = mail
            .run("", Some((GET, json!({"message_id":"23"}))), &token)
            .await;
        assert!(matches!(error, Err(ToolError::AccessRefused(_))));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn script_reads_only_listed_messages_in_this_session() {
        // Exercise the real interpreter but replace its only application reference.
        let fixture = r#"
            const m = {
                id: () => 23, sender: () => "Alice", subject: () => "Répétition",
                dateReceived: () => new Date(0), readStatus: () => false,
                content: () => "x".repeat(12001)
            };
            const rows = [m, m];
            rows.byId = n => n === 23 ? m : null;
            const mail = {accounts: [1], inbox: {messages: rows}};
        "#;
        let script = SCRIPT.replace(r#"const mail = Application("com.apple.mail");"#, fixture);
        assert!(!script.contains("Application("));
        let token = CancellationToken::new();
        let mail = AppleMail::new();
        let probe = mail.run(&script, None, &token).await.unwrap();
        assert_eq!(probe.data, json!({"ok":true}));
        let data = mail
            .run(&script, Some((LIST, json!({"limit":1}))), &token)
            .await
            .unwrap()
            .data;
        assert_eq!(data["result"].as_array().unwrap().len(), 1);
        assert_eq!(data["more_available"], true);
        assert_eq!(data["result"][0]["subject"], "Répétition");
        assert!(data["result"][0].get("body").is_none());
        let get = Some((GET, json!({"message_id":"23"})));
        assert!(
            AppleMail::new()
                .run(&script, get.clone(), &token)
                .await
                .is_err()
        );
        let data = mail.run(&script, get, &token).await.unwrap().data;
        assert_eq!(data["result"]["truncated"], true);
        assert_eq!(data["result"]["body"].as_str().unwrap().len(), 12000);
        let denied = mail
            .run(
                r#"function run() {throw Error("private -1743");}"#,
                None,
                &token,
            )
            .await
            .unwrap_err();
        assert!(denied.to_string().contains("Automation"));
        assert!(!denied.to_string().contains("private"));
        token.cancel();
        assert!(matches!(
            mail.run(&script, None, &token).await,
            Err(ToolError::Cancelled)
        ));
    }
}
