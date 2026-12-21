//! One field declaration drives deserialization, advertised schemas and validation.
use super::{Definition, ToolError, Value, invalid, json};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

pub(super) struct Operation {
    pub service: &'static str,
    pub write: bool,
    pub name: &'static str,
    pub definition: Definition,
    decode: fn(Value) -> Result<Value, serde_json::Error>,
}

fn describe_fields(definition: &mut Definition) {
    let Some(properties) = definition
        .input_schema
        .get_mut("properties")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    for (key, schema) in properties {
        let mut fields = serde_json::Map::new();
        fields.insert("type".into(), json!("string"));
        fields.insert("minLength".into(), json!(1));
        fields.insert("maxLength".into(), json!(limit(key)));
        if let Some(choices) = choices(key) {
            fields.insert("enum".into(), json!(choices));
        }
        if matches!(key.as_str(), "start" | "end" | "due") {
            fields.insert(
                "description".into(),
                json!("ISO 8601 with time zone, e.g. 2026-10-16T13:00:00Z"),
            );
        }
        *schema = Value::Object(fields);
    }
}

macro_rules! operation {
    ($service:literal, $write:literal, $name:ident, $description:literal, {$($field:ident: $ty:ty),*}) => {{
        #[derive(Deserialize, Serialize, JsonSchema)]
        #[serde(deny_unknown_fields)]
        struct Arguments {
            $($field: $ty,)*
        }
        let wire = concat!("microsoft_", $service, "_", stringify!($name));
        let mut definition = if $write {
            Definition::new::<Arguments, super::Receipt>(wire, $description)
        } else {
            Definition::new::<Arguments, super::Records>(wire, $description)
        };
        describe_fields(&mut definition);
        Operation {
            service: $service,
            write: $write,
            name: stringify!($name),
            definition,
            decode: |args| serde_json::to_value(serde_json::from_value::<Arguments>(args)?),
        }
    }};
}

static OPERATIONS: LazyLock<Vec<Operation>> = LazyLock::new(|| {
    vec![
        operation!(
            "calendar",
            false,
            list_events,
            "List up to 20 Outlook events, next seven days by default.",
            { start: Option<String>, end: Option<String> }
        ),
        operation!(
            "calendar",
            true,
            create_event,
            "Create a personal Outlook event without inviting anyone.",
            { subject: String, start: String, end: String, location: Option<String> }
        ),
        operation!(
            "mail",
            false,
            list_messages,
            "List the 20 newest Outlook Inbox messages with previews.",
            {}
        ),
        operation!(
            "mail",
            false,
            get_message,
            "Read an Outlook message as plain text using its ID.",
            { message_id: String }
        ),
        operation!(
            "mail",
            true,
            send_mail,
            "Send plain text via Outlook to one recipient after approval.",
            { to: String, subject: String, body: String }
        ),
        operation!(
            "onedrive",
            false,
            list_files,
            "List up to 20 files and folders in OneDrive. Omit folder_id for the root.",
            { folder_id: Option<String> }
        ),
        operation!(
            "onedrive",
            true,
            create_folder,
            "Create a folder in OneDrive. Omit folder_id for the root.",
            { name: String, folder_id: Option<String> }
        ),
        operation!(
            "contacts",
            false,
            list_contacts,
            "List up to 20 Outlook contacts, optionally by display name prefix.",
            { prefix: Option<String> }
        ),
        operation!(
            "contacts",
            true,
            create_contact,
            "Add an Outlook contact with an email address.",
            { given_name: String, email: String, surname: Option<String> }
        ),
        operation!(
            "todo",
            false,
            list_task_lists,
            "List up to 20 Microsoft To Do lists.",
            {}
        ),
        operation!(
            "todo",
            false,
            list_tasks,
            "List up to 20 tasks from a Microsoft To Do list.",
            { list_id: String }
        ),
        operation!(
            "todo",
            true,
            create_task_list,
            "Create a Microsoft To Do list.",
            { display_name: String }
        ),
        operation!(
            "todo",
            true,
            update_task_list,
            "Rename a Microsoft To Do list.",
            { list_id: String, display_name: String }
        ),
        operation!(
            "todo",
            true,
            delete_task_list,
            "Delete a Microsoft To Do list and all its tasks.",
            { list_id: String }
        ),
        operation!(
            "todo",
            true,
            create_task,
            "Add a task to a Microsoft To Do list.",
            { list_id: String, title: String, importance: Option<String>, due: Option<String> }
        ),
        operation!(
            "todo",
            true,
            update_task,
            "Change a Microsoft To Do task. Set status to completed to finish it or notStarted to reopen it.",
            { list_id: String, task_id: String, title: Option<String>, status: Option<String>, importance: Option<String>, due: Option<String> }
        ),
        operation!(
            "todo",
            true,
            delete_task,
            "Delete one task from a Microsoft To Do list.",
            { list_id: String, task_id: String }
        ),
    ]
});

pub(super) fn enabled(service: &str, write: bool) -> impl Iterator<Item = &'static Operation> {
    OPERATIONS
        .iter()
        .filter(move |op| op.service == service && (write || !op.write))
}

fn choices(key: &str) -> Option<&'static [&'static str]> {
    match key {
        "status" => Some(&[
            "notStarted",
            "inProgress",
            "completed",
            "waitingOnOthers",
            "deferred",
        ]),
        "importance" => Some(&["low", "normal", "high"]),
        _ => None,
    }
}

fn limit(key: &str) -> usize {
    match key {
        "body" => 10_000,
        id if id.ends_with("_id") => 1024,
        _ => 256,
    }
}

impl Operation {
    pub(super) fn validate(&self, args: Value) -> Result<Value, ToolError> {
        let error = || invalid("Check the required Microsoft tool parameters.");
        for (key, value) in args.as_object().ok_or_else(error)? {
            let s = value.as_str().ok_or_else(error)?;
            if s.trim().is_empty() || s.chars().count()>limit(key)
                || (key!="body" && s.chars().any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{2028}'|'\u{2029}')))
                || choices(key).is_some_and(|allowed|!allowed.contains(&s))
            {return Err(error());}
            if key.ends_with("_id")
                && !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_!+=~-".contains(&b))
            {
                return Err(invalid("Use the item ID from a Microsoft list result."));
            }
            if matches!(key.as_str(), "email" | "to")
                && (!s.split_once('@').is_some_and(|(local, domain)| {
                    !local.is_empty() && !domain.is_empty() && !domain.contains('@')
                }) || s.contains([';', ',', '<', '>'])
                    || s.contains(char::is_whitespace))
            {
                return Err(invalid("Provide a single email address."));
            }
        }
        let mut parsed = (self.decode)(args).map_err(|_| error())?;
        parsed
            .as_object_mut()
            .ok_or_else(error)?
            .retain(|_, v| !v.is_null());
        Ok(parsed)
    }
}
