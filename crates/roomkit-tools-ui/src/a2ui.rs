//! Translation between our small tool vocabulary and the A2UI 1.0 Basic catalog.
use roomkit_tools_core::ToolError;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{UiComponent as Node, UiFact, UiIcon, components::Tree, invalid};

const CATALOG: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";

fn binding(id: &str) -> Value {
    json!({"@path": format!("/{id}")})
}

fn initial(tree: &Tree) -> Map<String, Value> {
    tree.0
        .iter()
        .filter_map(|(id, node)| match node {
            Node::TextField { .. } => Some((id.clone(), json!(""))),
            Node::CheckBox { .. } => Some((id.clone(), json!(false))),
            Node::ChoicePicker { .. } => Some((id.clone(), json!([]))),
            Node::Column { .. }
            | Node::Row { .. }
            | Node::Card { .. }
            | Node::Image { .. }
            | Node::Tabs { .. }
            | Node::Metrics { .. }
            | Node::Details { .. }
            | Node::Text { .. }
            | Node::Button { .. } => None,
        })
        .collect()
}

fn icon_name(icon: UiIcon) -> &'static str {
    match icon {
        UiIcon::Calendar => "calendarToday",
        UiIcon::Location => "locationOn",
        UiIcon::Person => "person",
        UiIcon::Payment => "payment",
        UiIcon::Home => "home",
        UiIcon::Star => "star",
        UiIcon::Check => "check",
        UiIcon::Info => "info",
    }
}

// Compile compact agent input into ordinary Basic catalog components. Generated
// IDs use the same reserved namespace as button captions.
fn facts(out: &mut Vec<Value>, id: &str, items: &[UiFact], metrics: bool) -> Value {
    let mut children = vec![];
    for (index, item) in items.iter().enumerate() {
        let entry = format!("{id}:{index}");
        let icon = format!("{entry}:icon");
        let label = format!("{entry}:label");
        let value = format!("{entry}:value");
        let group = format!("{entry}:group");
        out.push(json!({"id":icon,"component":"Icon","name":icon_name(item.icon)}));
        if metrics {
            let head = format!("{entry}:head");
            out.push(json!({"id":label,"component":"Text","variant":"caption","text":item.label}));
            out.push(json!({"id":value,"component":"Text","text":format!("## {}",item.value)}));
            out.push(json!({"id":head,"component":"Row","align":"center","children":[icon,label]}));
            out.push(json!({"id":group,"component":"Column","children":[head,value]}));
            out.push(json!({"id":entry,"component":"Card","child":group,"weight":1}));
        } else {
            if index > 0 {
                let line = format!("{entry}:line");
                out.push(json!({"id":line,"component":"Divider"}));
                children.push(line);
            }
            out.push(json!({"id":label,"component":"Text","text":format!("**{}**", item.label)}));
            out.push(json!({"id":value,"component":"Text","text":item.value}));
            out.push(json!({"id":group,"component":"Column","children":[label,value],"weight":1}));
            out.push(json!({"id":entry,"component":"Row","align":"start","children":[icon,group]}));
        }
        children.push(entry);
    }
    if metrics {
        json!({"id":id,"component":"Row","children":children})
    } else {
        let column = format!("{id}:items");
        out.push(json!({"id":column,"component":"Column","children":children}));
        json!({"id":id,"component":"Card","child":column})
    }
}

fn components(tree: &Tree, revision: u64) -> Vec<Value> {
    let mut result = Vec::new();
    for node in tree.0.values() {
        let id = node.id();
        let component = match node {
            Node::Column { children, .. } => {
                json!({"id":id,"component":"Column","children":children})
            }
            Node::Row { children, .. } => json!({"id":id,"component":"Row","children":children}),
            Node::Card { child, .. } => json!({"id":id,"component":"Card","child":child}),
            Node::Image {
                asset, description, ..
            } => {
                json!({"id":id,"component":"Image","url":format!("asset://roomkit/{asset}"),
                       "description":description,"fit":"cover","variant":"largeFeature"})
            }
            Node::Tabs { tabs, .. } => {
                let tabs: Vec<_> = tabs
                    .iter()
                    .map(|tab| json!({"title":tab.title,"child":tab.child}))
                    .collect();
                json!({"id":id,"component":"Tabs","tabs":tabs})
            }
            Node::Metrics { items, .. } => facts(&mut result, id, items, true),
            Node::Details { items, .. } => facts(&mut result, id, items, false),
            Node::Text { text, .. } => json!({"id":id,"component":"Text","text":text}),
            Node::TextField { label, .. } => {
                json!({"id":id,"component":"TextField","label":label,"value":binding(id)})
            }
            Node::CheckBox { label, .. } => {
                json!({"id":id,"component":"CheckBox","label":label,"value":binding(id)})
            }
            Node::ChoicePicker {
                label,
                options,
                multiple,
                ..
            } => {
                let variant = if *multiple {
                    "multipleSelection"
                } else {
                    "mutuallyExclusive"
                };
                let choices: Vec<_> = options
                    .iter()
                    .map(|s| json!({"label":s,"value":s}))
                    .collect();
                json!({"id":id,"component":"ChoicePicker","label":label,"options":choices,
                       "variant":variant,"displayStyle":"chips","value":binding(id)})
            }
            Node::Button { label, fields, .. } => {
                // ':' is unavailable to model-supplied IDs.
                let caption = format!("{id}:caption");
                result.push(json!({"id":caption,"component":"Text","text":label}));
                let mut context = Map::new();
                context.insert("revision".into(), json!(revision));
                for field in fields {
                    context.insert(field.clone(), binding(field));
                }
                json!({"id":id,"component":"Button","child":caption,
                       "action":{"event":{"name":id,"context":context}}})
            }
        };
        result.push(component);
    }
    result
}

pub(super) fn messages(
    id: &str,
    revision: u64,
    old: Option<&Tree>,
    next: Option<&Tree>,
) -> Vec<Value> {
    let Some(tree) = next else {
        return vec![json!({"version":"1.0","deleteSurface":{"surfaceId":id}})];
    };
    let nodes = components(tree, revision);
    let data = initial(tree);
    let Some(previous) = old else {
        return vec![
            json!({"version":"1.0","createSurface":{"surfaceId":id,"catalogId":CATALOG,
                       "components":nodes,"dataModel":data}}),
        ];
    };
    // An update refreshes button revisions but never resends live field values.
    let before = initial(previous);
    let mut messages = vec![];
    for key in before
        .keys()
        .filter(|k| !data.contains_key(*k))
        .chain(data.keys().filter(|k| {
            before.get(*k) != data.get(*k)
                || matches!(
                    (previous.0.get(*k), tree.0.get(*k)),
                    (Some(Node::ChoicePicker {options: a, multiple: m, ..}),
                     Some(Node::ChoicePicker {options: b, multiple: n, ..})) if a != b || m != n
                )
        }))
    {
        messages.push(json!({"version":"1.0","updateDataModel":{
            "surfaceId":id,"path":format!("/{key}"),"value":data.get(key)}}));
    }
    messages.push(json!({"version":"1.0","updateComponents":{"surfaceId":id,"components":nodes}}));
    messages
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: String,
    action: Action,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Action {
    surface_id: String,
    source_component_id: String,
    name: String,
    timestamp: String,
    context: Map<String, Value>,
}

pub(super) fn answer(
    id: &str,
    revision: u64,
    tree: &Tree,
    message: Value,
) -> Result<Value, ToolError> {
    let Reply {
        version,
        mut action,
    } = serde_json::from_value(message).map_err(|_| invalid("Expected an A2UI action"))?;
    if version != "1.0"
        || action.surface_id != id
        || action.source_component_id != action.name
        || action.timestamp.parse::<jiff::Timestamp>().is_err()
        || action.context.remove("revision").and_then(|n| n.as_u64()) != Some(revision)
    {
        return Err(invalid("Invalid or stale UI action"));
    }
    let Some(Node::Button { fields, .. }) = tree.0.get(&action.name) else {
        return Err(invalid("Unknown UI button"));
    };
    if fields.len() != action.context.len() {
        return Err(invalid("Unexpected UI fields"));
    }
    for key in fields {
        match (tree.0.get(key), action.context.get(key)) {
            (Some(Node::CheckBox { .. }), Some(Value::Bool(_))) => {}
            (Some(Node::TextField { .. }), Some(Value::String(s)))
                if s.len() <= 2048 && !s.contains('\0') => {}
            (
                Some(Node::ChoicePicker {
                    options, multiple, ..
                }),
                Some(Value::Array(values)),
            ) => {
                if values.len() > options.len()
                    || (!multiple && values.len() > 1)
                    || values.iter().enumerate().any(|(i, v)| {
                        !options.iter().any(|s| v == s)
                            || values.iter().take(i).any(|prev| prev == v)
                    })
                {
                    return Err(invalid("Invalid UI selection"));
                }
            }
            _ => return Err(invalid("Missing or invalid UI field value")),
        }
    }
    Ok(json!({"button": action.name, "revision":revision, "fields":action.context}))
}
