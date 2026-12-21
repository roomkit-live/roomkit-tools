//! Paths are always relative to the delegated Graph /v1.0/me endpoint.
use super::{ToolError, Value, invalid, json};
use jiff::Timestamp;
use std::time::Duration;

fn date(value: &str) -> Result<Timestamp, ToolError> {
    value
        .parse()
        .map_err(|_| invalid("Specify an ISO 8601 date and time with a time zone."))
}

fn interval(a: &Value) -> Result<(Timestamp, Timestamp), ToolError> {
    let error = || invalid("Choose a positive calendar interval of at most one year.");
    let start = a
        .get("start")
        .and_then(Value::as_str)
        .map(date)
        .transpose()?
        .unwrap_or_else(Timestamp::now);
    let end = if let Some(s) = a.get("end").and_then(Value::as_str) {
        date(s)?
    } else {
        start
            .checked_add(Duration::from_hours(7 * 24))
            .map_err(|_| error())?
    };
    if end <= start || (end - start).as_secs_f64() > 366. * 86400. {
        return Err(error());
    }
    Ok((start, end))
}

fn utc(time: Timestamp) -> Value {
    json!({"dateTime":time.to_string().trim_end_matches('Z'),"timeZone":"UTC"})
}

// IDs already passed the ASCII allowlist. Escape the three reserved characters.
fn id(a: &Value, key: &str) -> String {
    a.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .replace('!', "%21")
        .replace('+', "%2B")
        .replace('=', "%3D")
}

fn children(a: &Value) -> String {
    if a.get("folder_id").is_some() {
        format!("/drive/items/{}/children", id(a, "folder_id"))
    } else {
        "/drive/root/children".into()
    }
}

pub(super) fn read(name: &str, a: &Value, probe: bool) -> Result<(Value, &'static str), ToolError> {
    let mut params = serde_json::Map::new();
    params.insert("$top".into(), json!(if probe { 1 } else { 20 }));
    let (path, fields) = match name {
        "list_events" => {
            let (start, end) = interval(a)?;
            params.insert("startDateTime".into(), json!(start.to_string()));
            params.insert("endDateTime".into(), json!(end.to_string()));
            params.insert("$orderby".into(), json!("start/dateTime"));
            (
                "/calendar/calendarView".into(),
                "id,subject,start,end,location,isAllDay,isCancelled",
            )
        }
        "list_messages" => {
            params.insert("$orderby".into(), json!("receivedDateTime desc"));
            (
                "/mailFolders/inbox/messages".into(),
                "id,subject,from,receivedDateTime,isRead,bodyPreview",
            )
        }
        "get_message" => {
            params.clear();
            (
                format!("/messages/{}", id(a, "message_id")),
                "id,subject,from,receivedDateTime,body",
            )
        }
        "list_files" => (
            children(a),
            "id,name,size,folder,lastModifiedDateTime,webUrl",
        ),
        "list_contacts" => {
            if let Some(prefix) = a.get("prefix").and_then(Value::as_str) {
                params.insert(
                    "$filter".into(),
                    json!(format!(
                        "startswith(displayName,'{}')",
                        prefix.replace('\'', "''")
                    )),
                );
            }
            (
                "/contacts".into(),
                "id,displayName,emailAddresses,mobilePhone",
            )
        }
        "list_task_lists" => ("/todo/lists".into(), "id,displayName"),
        "list_tasks" => (
            format!("/todo/lists/{}/tasks", id(a, "list_id")),
            "id,title,status,dueDateTime,importance",
        ),
        _ => return Err(invalid("Unsupported Microsoft read operation.")),
    };
    // To Do may reject multi-field projections. Filter its results locally.
    if !matches!(name, "list_task_lists" | "list_tasks") {
        params.insert("$select".into(), json!(if probe { "id" } else { fields }));
    }
    Ok((json!({"method":"GET","path":path,"params":params}), fields))
}

pub(super) fn write(name: &str, a: &Value) -> Result<Value, ToolError> {
    let list = || format!("/todo/lists/{}", id(a, "list_id"));
    let task = || format!("{}/tasks/{}", list(), id(a, "task_id"));
    let (method, path, body) = match name {
        "create_event" => {
            let (start, end) = interval(a)?;
            let mut event = json!({"subject":a.get("subject"),"start":utc(start),"end":utc(end)});
            if let Some(location) = a.get("location") {
                event
                    .as_object_mut()
                    .ok_or_else(super::malformed)?
                    .insert("location".into(), json!({"displayName":location}));
            }
            ("POST", "/calendar/events".into(), event)
        }
        "send_mail" => (
            "POST",
            "/sendMail".into(),
            json!({"message":{
                "subject":a.get("subject"),"body":{"contentType":"Text","content":a.get("body")},
                "toRecipients":[{"emailAddress":{"address":a.get("to")}}]
            }}),
        ),
        "create_folder" => {
            let folder = a.get("name").and_then(Value::as_str).unwrap_or_default();
            if folder.contains(['/', '\\']) || matches!(folder, "." | "..") {
                return Err(invalid("Choose a folder name without a path."));
            }
            (
                "POST",
                children(a),
                json!({"name":folder,"folder":{},"@microsoft.graph.conflictBehavior":"fail"}),
            )
        }
        "create_contact" => (
            "POST",
            "/contacts".into(),
            json!({
                "givenName":a.get("given_name"),"surname":a.get("surname").and_then(Value::as_str).unwrap_or_default(),
                "emailAddresses":[{"address":a.get("email")}]
            }),
        ),
        "create_task_list" => (
            "POST",
            "/todo/lists".into(),
            json!({"displayName":a.get("display_name")}),
        ),
        "update_task_list" => (
            "PATCH",
            list(),
            json!({"displayName":a.get("display_name")}),
        ),
        "delete_task_list" => ("DELETE", list(), Value::Null),
        "delete_task" => ("DELETE", task(), Value::Null),
        "create_task" | "update_task" => {
            let mut changes = serde_json::Map::new();
            for field in ["title", "status", "importance"] {
                if let Some(value) = a.get(field) {
                    changes.insert(field.into(), value.clone());
                }
            }
            if let Some(due) = a.get("due").and_then(Value::as_str) {
                changes.insert("dueDateTime".into(), utc(date(due)?));
            }
            if changes.is_empty() {
                return Err(invalid("Specify at least one change to the task."));
            }
            if name == "create_task" {
                ("POST", format!("{}/tasks", list()), Value::Object(changes))
            } else {
                ("PATCH", task(), Value::Object(changes))
            }
        }
        _ => return Err(invalid("Unsupported Microsoft write operation.")),
    };
    Ok(json!({"method":method,"path":path,"body":body}))
}
