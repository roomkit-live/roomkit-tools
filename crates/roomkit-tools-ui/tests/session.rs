//! Surface lifecycle, untrusted inputs and renderer replies.
use roomkit_tools_core::ToolError;
use roomkit_tools_ui::{DismissUiInput, ShowUiInput, UiSession, UpdateUiInput};
use serde_json::{Value, from_value, json};
use tokio_util::sync::CancellationToken;

fn form() -> serde_json::Result<ShowUiInput> {
    from_value(json!({"components":[
        {"kind":"column","id":"root","children":["title","city","bus","ok"]},
        {"kind":"text","id":"title","text":"Where?"},
        {"kind":"text_field","id":"city","label":"City"},
        {"kind":"check_box","id":"bus","label":"By bus"},
        {"kind":"button","id":"ok","label":"Choose","fields":["city","bus"]}
    ]}))
}

fn patch(nodes: &Value) -> serde_json::Result<UpdateUiInput> {
    from_value(json!({"revision":1,"components":nodes}))
}

fn action() -> Value {
    json!({"version":"1.0","action":{"name":"ok","sourceComponentId":"ok","surfaceId":"S",
        "timestamp":"2026-01-01T10:00:00Z","context":{"revision":1,"city":"Montréal","bus":false}}})
}

#[tokio::test]
async fn only_an_adjacent_section_can_supply_a_missing_choice_label() {
    let ui = UiSession::new("kyoto").unwrap();
    let token = CancellationToken::new();
    let question = json!({"kind":"text","id":"step","text":"## Quand partir ?"});
    let picker = json!({"kind":"choice_picker","id":"season","options":["Été","Hiver"]});
    let button = json!({"kind":"button","id":"next","label":"Suite","fields":["season"]});
    for nodes in [
        json!([picker]),
        json!([{"kind":"text","id":"intro","text":"# Kyoto"},picker]),
        json!([question, button, picker]),
        json!([question,picker,{"kind":"card","id":"other","child":"step"}]),
        json!([question,picker,{"kind":"column","id":"other","children":["season"]}]),
        json!([{"kind":"text","id":"q","text":"## One\nTwo"},picker]),
        json!([{"kind":"text","id":"q","text":format!("## {}", "é".repeat(65))},picker]),
    ] {
        let input = from_value(json!({"components":nodes})).unwrap();
        let error = ui.show_ui(input, &token).await.unwrap_err().to_string();
        assert!(
            error.contains("season") && error.contains("label"),
            "{error}"
        );
    }
    let nodes = json!([question, picker, button]);
    let input = from_value(json!({"components":nodes})).unwrap();
    let result = ui.show_ui(input, &token).await.unwrap();
    assert_eq!(result.data.revision, 1);
    let components = &result.data.messages[0]["createSurface"]["components"];
    let choice = components
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "season")
        .unwrap();
    assert_eq!(choice["label"], "Quand partir ?");
    assert!(ui.update_ui(patch(&nodes).unwrap(), &token).await.is_err());
    let replacement = from_value(json!({"revision":1,"replace":true,"components":nodes})).unwrap();
    assert_eq!(
        ui.update_ui(replacement, &token)
            .await
            .unwrap()
            .data
            .revision,
        2
    );
}

#[tokio::test]
async fn edits_keep_fields_and_replies_are_single_use() {
    let ui = UiSession::new("S").unwrap();
    let token = CancellationToken::new();
    let out = ui.show_ui(form().unwrap(), &token).await.unwrap();
    assert_eq!(out.text, "UI open (revision 1).");
    let view = &out.data.messages[0]["createSurface"];
    assert_eq!(view["dataModel"], json!({"city":"","bus":false}));
    let nodes = view["components"].as_array().unwrap();
    let button = nodes.iter().find(|n| n["id"] == "ok").unwrap();
    assert_eq!(
        button["action"]["event"]["context"],
        json!({
            "revision":1, "bus":{"@path":"/bus"}, "city":{"@path":"/city"}
        })
    );
    assert!(ui.show_ui(form().unwrap(), &token).await.is_err());
    let clone = ui.clone();
    let (first, second) = tokio::join!(ui.accept_action(action()), clone.accept_action(action()));
    assert_ne!(first.is_ok(), second.is_ok());
    assert_eq!(
        first.or(second).unwrap(),
        json!({"revision":1,"button":"ok","fields":{"city":"Montréal","bus":false}})
    );
    let edit = patch(&json!([{"kind":"text","id":"title","text":"Next?"}])).unwrap();
    let out = ui.update_ui(edit.clone(), &token).await.unwrap();
    assert_eq!(out.data.revision, 2);
    assert_eq!(out.data.messages.len(), 1);
    assert_eq!(out.data.messages[0]["updateComponents"]["surfaceId"], "S");
    let error = ui.update_ui(edit, &token).await.unwrap_err();
    assert!(matches!(error, ToolError::InvalidInput(message)
        if message.contains("Stale UI revision 1. Current revision is 2.")));
    assert!(ui.accept_action(action()).await.is_err());
    let error = ui
        .dismiss_ui(DismissUiInput { revision: 1 }, &token)
        .await
        .unwrap_err();
    assert!(matches!(error, ToolError::InvalidInput(message)
        if message.contains("Current revision is 2.")));
    let closed = ui
        .dismiss_ui(DismissUiInput { revision: 2 }, &token)
        .await
        .unwrap();
    assert_eq!(
        closed.data.messages[0],
        json!({"version":"1.0","deleteSurface":{"surfaceId":"S"}})
    );
    assert!(ui.accept_action(action()).await.is_err());
    assert_eq!(
        ui.show_ui(form().unwrap(), &token)
            .await
            .unwrap()
            .data
            .revision,
        4
    );
    assert!(ui.accept_action(action()).await.is_err());
}

#[tokio::test]
async fn rejects_foreign_buttons_and_extra_or_wrong_fields_without_consuming_reply() {
    let ui = UiSession::new("S").unwrap();
    ui.show_ui(form().unwrap(), &CancellationToken::new())
        .await
        .unwrap();
    for (path, value) in [
        ("/version", json!("v0.9")),
        ("/action/surfaceId", json!("other")),
        ("/action/timestamp", json!("yesterday")),
        ("/action/sourceComponentId", json!("city")),
        ("/action/name", json!("shell")),
        ("/action/context/revision", json!(2)),
        ("/action/context/bus", json!(0)),
        ("/action/context/city", json!("x".repeat(2049))),
        (
            "/action/context",
            json!({"revision":1,"bus":true,"other":"x"}),
        ),
    ] {
        let mut bad = action();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(ui.accept_action(bad).await.is_err(), "{path}");
    }
    ui.accept_action(action()).await.unwrap();
}

#[tokio::test]
async fn a_bad_edit_or_cancellation_does_not_change_the_view() {
    let ui = UiSession::new("S").unwrap();
    let token = CancellationToken::new();
    ui.show_ui(form().unwrap(), &token).await.unwrap();
    for nodes in [
        json!([]),
        json!([{"kind":"card","id":"root","child":"root"}]),
        json!([{"kind":"card","id":"root","child":"missing"}]),
        json!([{"kind":"row","id":"root","children":["title","title"]}]),
        json!([{"kind":"text","id":"ghost","text":"x"}]),
        json!([{"kind":"text","id":"city","text":"No longer an input"}]),
        json!([{"kind":"button","id":"ok","label":"OK","fields":["city","city"]}]),
        json!([{"kind":"text","id":"title","text":"x"},{"kind":"text","id":"title","text":"y"}]),
        json!([{"kind":"text","id":"title","text":"x".repeat(2049)}]),
    ] {
        assert!(ui.update_ui(patch(&nodes).unwrap(), &token).await.is_err());
    }
    token.cancel();
    assert!(matches!(
        ui.dismiss_ui(DismissUiInput { revision: 1 }, &token).await,
        Err(ToolError::Cancelled)
    ));
    ui.accept_action(action()).await.unwrap();
}

#[tokio::test]
async fn unlinked_nodes_are_pruned_and_input_paths_are_removed() {
    let ui = UiSession::new("S").unwrap();
    let token = CancellationToken::new();
    ui.show_ui(form().unwrap(), &token).await.unwrap();
    let next = patch(&json!([{"kind":"card","id":"root","child":"note"},
        {"kind":"text_field","id":"note","label":"Note"}]))
    .unwrap();
    let messages = ui.update_ui(next, &token).await.unwrap().data.messages;
    assert_eq!(messages.len(), 4);
    assert_eq!(
        messages[0]["updateDataModel"],
        json!({"surfaceId":"S","path":"/bus","value":null})
    );
    assert_eq!(
        messages[2]["updateDataModel"],
        json!({"surfaceId":"S","path":"/note","value":""})
    );
    assert_eq!(
        messages[3]["updateComponents"]["components"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let mut stale = action();
    stale["action"]["context"]["revision"] = json!(2);
    assert!(ui.accept_action(stale).await.is_err());
}

#[tokio::test]
async fn bounds_and_catalog_are_enforced() {
    assert!(UiSession::new("").is_err());
    for node in [
        json!({"kind":"html","id":"root"}),
        json!({"kind":"text","id":"root","text":"x","url":"y"}),
    ] {
        assert!(from_value::<ShowUiInput>(json!({"components":[node]})).is_err());
    }
    let ui = UiSession::new("S").unwrap();
    for (n, size) in [(64, 1), (40, 2048)] {
        let mut nodes: Vec<_> = (0..n)
            .map(|i| json!({"kind":"text","id":i.to_string(),"text":"x".repeat(size)}))
            .collect();
        nodes.push(json!({"kind":"column","id":"root","children":(0..n).map(|i|i.to_string()).collect::<Vec<_>>()}));
        let input = from_value(json!({"components":nodes}));
        assert!(
            ui.show_ui(input.unwrap(), &CancellationToken::new())
                .await
                .is_err()
        );
    }
    let mut nodes = vec![json!({"kind":"text","id":"end","text":"last"})];
    for i in (0..8).rev() {
        nodes.push(
            json!({"kind":"card","id":if i==0 {"root".into()}else{i.to_string()},
            "child":if i==7 {"end".into()}else{(i+1).to_string()}}),
        );
    }
    let deep = from_value(json!({"components":nodes}));
    assert!(
        ui.show_ui(deep.unwrap(), &CancellationToken::new())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn implicit_column_keeps_display_order_and_never_reinterprets_a_patch() {
    let ui = UiSession::new("S").unwrap();
    let token = CancellationToken::new();
    let input = from_value(json!({"components":[
        {"kind":"text_field","id":"where","label":"Where?"},
        {"kind":"button","id":"go","label":"Go","fields":["where"]}
    ]}))
    .unwrap();
    let out = ui.show_ui(input, &token).await.unwrap();
    let nodes = out.data.messages[0]["createSurface"]["components"]
        .as_array()
        .unwrap();
    let root = nodes.iter().find(|node| node["id"] == "root").unwrap();
    assert_eq!(
        root,
        &json!({"id":"root","component":"Column","children":["where","go"]})
    );
    let edit = patch(&json!([{"kind":"text","id":"extra","text":"unlinked"}])).unwrap();
    let error = ui.update_ui(edit, &token).await.unwrap_err();
    assert!(error.to_string().contains("replace=true"));
}

#[tokio::test]
async fn next_screen_groups_buttons_without_repeating_their_ids_in_root() {
    let ui = UiSession::new("S").unwrap();
    let token = CancellationToken::new();
    ui.show_ui(form().unwrap(), &token).await.unwrap();
    ui.accept_action(action()).await.unwrap();

    let screen = json!({"revision":1, "replace":true, "components":[
        {"kind":"text","id":"summary","text":"Rome"},
        {"kind":"text_field","id":"city","label":"Departure"},
        {"kind":"row","id":"actions","children":["btn_visites","stay"]},
        {"kind":"button","id":"stay","label":"Hotels"},
        {"kind":"button","id":"btn_visites","label":"Visits","fields":["city"]}
    ]});
    let update: UpdateUiInput = from_value(screen).unwrap();
    let out = ui.update_ui(update.clone(), &token).await.unwrap();
    assert_eq!(out.data.revision, 2);
    // Retain city, remove bus, and make the old submit button unreachable.
    let messages = out.data.messages;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["updateDataModel"]["path"], "/bus");
    let nodes = messages[1]["updateComponents"]["components"]
        .as_array()
        .unwrap();
    let node = |id: &str| nodes.iter().find(|n| n["id"] == id).unwrap();
    assert_eq!(
        node("root")["children"],
        json!(["summary", "city", "actions"])
    );
    assert_eq!(node("actions")["children"], json!(["btn_visites", "stay"]));
    assert_eq!(
        node("btn_visites")["action"]["event"]["context"]["revision"],
        2
    );
    assert!(!nodes.iter().any(|n| n["id"] == "ok"));
    assert!(ui.update_ui(update, &token).await.is_err());
    let next = json!({"version":"1.0","action":{"name":"btn_visites","sourceComponentId":"btn_visites",
        "surfaceId":"S","timestamp":"2026-01-01T10:00:00Z","context":{"revision":2,"city":"Montréal"}}});
    assert_eq!(
        ui.accept_action(next).await.unwrap()["button"],
        "btn_visites"
    );
}

#[tokio::test]
async fn failed_replacement_does_not_reuse_old_nodes_or_reopen_the_click() {
    let ui = UiSession::new("S").unwrap();
    let token = CancellationToken::new();
    ui.show_ui(form().unwrap(), &token).await.unwrap();
    ui.accept_action(action()).await.unwrap();
    for nodes in [
        json!([{"kind":"row","id":"actions","children":["btn_visites"]}]),
        json!([{"kind":"card","id":"root","child":"ok"}]),
        json!([{"kind":"card","id":"group","child":"group"}]),
        json!([{"kind":"text","id":"root","text":"Rome"},
               {"kind":"button","id":"orphan","label":"Visits"}]),
        json!([{"kind":"button","id":"next","label":"Next","fields":["city"]}]),
    ] {
        let edit = from_value(json!({"revision":1,"replace":true,"components":nodes})).unwrap();
        assert!(ui.update_ui(edit, &token).await.is_err());
    }
    assert!(ui.accept_action(action()).await.is_err());
    let retry = from_value(json!({"revision":1,"replace":true,"components":[
        {"kind":"text","id":"summary","text":"Rome"},
        {"kind":"button","id":"btn_visites","label":"Visits"}
    ]}))
    .unwrap();
    assert_eq!(ui.update_ui(retry, &token).await.unwrap().data.revision, 2);
}

#[tokio::test]
async fn summary_and_tab_pages_compile_to_basic_catalog_components() {
    let ui = UiSession::new("demo").unwrap();
    let input = from_value(json!({"components":[
        {"kind":"metrics","id":"facts","items":[
            {"label":"Group","value":"4","icon":"person"},
            {"label":"Start","value":"June","icon":"calendar"}
        ]},
        {"kind":"tabs","id":"plan","tabs":[
            {"title":"First","child":"first"},{"title":"Second","child":"second"}
        ]},
        {"kind":"details","id":"first","items":[
            {"label":"Morning","value":"Workshop","icon":"location"},
            {"label":"Afternoon","value":"Lunch"}
        ]},
        {"kind":"text","id":"second","text":"Free day"}
    ]}))
    .unwrap();
    let out = ui.show_ui(input, &CancellationToken::new()).await.unwrap();
    let nodes = out.data.messages[0]["createSurface"]["components"]
        .as_array()
        .unwrap();
    let node = |id: &str| nodes.iter().find(|n| n["id"] == id).unwrap();
    assert_eq!(node("root")["children"], json!(["facts", "plan"]));
    assert_eq!(node("plan")["component"], "Tabs");
    assert_eq!(
        node("plan")["tabs"][0],
        json!({"title":"First","child":"first"})
    );
    assert_eq!(node("first")["component"], "Card");
    assert_eq!(node("facts")["component"], "Row");
    assert!(nodes.iter().any(|n| n["component"] == "Divider"));
    assert!(nodes.iter().any(|n| n["name"] == "calendarToday"));
    assert!(nodes.iter().any(|n| n["name"] == "locationOn"));
    // All generated children are present and reachable exactly once.
    let mut pending = vec!["root"];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(id) = pending.pop() {
        assert!(seen.insert(id));
        let current = node(id);
        if let Some(child) = current["child"].as_str() {
            pending.push(child);
        }
        if let Some(children) = current["children"].as_array() {
            pending.extend(children.iter().map(|c| c.as_str().unwrap()));
        }
        if let Some(tabs) = current["tabs"].as_array() {
            pending.extend(tabs.iter().map(|t| t["child"].as_str().unwrap()));
        }
    }
    assert_eq!(seen.len(), nodes.len());
}

#[tokio::test]
async fn tab_references_and_card_limits_are_validated_before_opening() {
    let ui = UiSession::new("S").unwrap();
    for nodes in [
        json!([{"kind":"tabs","id":"root","tabs":[]}]),
        json!([{"kind":"tabs","id":"root","tabs":[{"title":"A","child":"absent"}]}]),
        json!([{"kind":"tabs","id":"root","tabs":[{"title":"A","child":"root"}]}]),
        json!([{"kind":"tabs","id":"root","tabs":[{"title":"A","child":"a"},{"title":"B","child":"a"}]},
               {"kind":"text","id":"a","text":"same"}]),
        json!([{"kind":"metrics","id":"f","items":vec![json!({"label":"Cost","value":"1"});5]}]),
        json!([{"kind":"details","id":"d","items":[{"label":"Cost","value":""}]}]),
        json!([{"kind":"choice_picker","id":"opt","label":"Test","options":["x","x"]}]),
    ] {
        let input = from_value(json!({"components":nodes})).unwrap();
        assert!(ui.show_ui(input, &CancellationToken::new()).await.is_err());
    }
    let unknown = json!({"kind":"details","id":"d","items":[
        {"label":"Cost","value":"1","icon":"external"}
    ]});
    assert!(from_value::<ShowUiInput>(json!({"components":[unknown]})).is_err());
}

#[tokio::test]
async fn choice_picker_rejects_unknown_duplicate_and_excess_values() {
    let token = CancellationToken::new();
    for multiple in [false, true] {
        let ui = UiSession::new("S").unwrap();
        let picker = json!({"kind":"choice_picker","id":"style","label":"Style",
            "options":["Art","Music"],"multiple":multiple});
        let form = from_value(json!({"components":[picker,
            {"kind":"button","id":"ok","label":"Choose","fields":["style"]}
        ]}))
        .unwrap();
        let out = ui.show_ui(form, &token).await.unwrap();
        let view = &out.data.messages[0]["createSurface"];
        assert_eq!(view["dataModel"]["style"], json!([]));
        let pick = |values: Value| {
            let mut reply = action();
            reply["action"]["context"] = json!({"revision":1,"style":values});
            reply
        };
        for bad in [
            json!("Art"),
            json!([true]),
            json!(["Missing"]),
            json!(["Music", "Music"]),
        ] {
            assert!(ui.accept_action(pick(bad)).await.is_err());
        }
        let both = json!(["Art", "Music"]);
        if !multiple {
            assert!(ui.accept_action(pick(both.clone())).await.is_err());
        }
        let good = if multiple { both } else { json!(["Music"]) };
        let reply = ui.accept_action(pick(good.clone())).await.unwrap();
        assert_eq!(reply["fields"]["style"], good);
        let edit = patch(&json!([picker])).unwrap();
        assert_eq!(
            ui.update_ui(edit, &token)
                .await
                .unwrap()
                .data
                .messages
                .len(),
            1
        );
        let mut changed = picker;
        changed["options"] = json!(["Art", "Cinema"]);
        let edit = from_value(json!({"revision":2,"components":[changed]})).unwrap();
        let messages = ui.update_ui(edit, &token).await.unwrap().data.messages;
        assert_eq!(
            messages[0]["updateDataModel"],
            json!({"surfaceId":"S","path":"/style","value":[]})
        );
    }
}

#[tokio::test]
async fn images_use_local_asset_keys_and_accessible_descriptions() {
    let ui = UiSession::new("photos").unwrap();
    let token = CancellationToken::new();
    let show = |asset: &str, description: &str| {
        from_value(json!({"components":[
            {"kind":"image", "id":"cover", "asset":asset, "description":description}
        ]}))
        .unwrap()
    };
    for asset in [
        "",
        "../secrets",
        "https://example.com",
        "file:path",
        "a%2fb",
        &"x".repeat(65),
    ] {
        assert!(ui.show_ui(show(asset, "Cover"), &token).await.is_err());
    }
    assert!(ui.show_ui(show("city", " "), &token).await.is_err());
    let out = ui
        .show_ui(show("city_1", "Rome at dusk"), &token)
        .await
        .unwrap();
    let nodes = out.data.messages[0]["createSurface"]["components"]
        .as_array()
        .unwrap();
    assert!(nodes.contains(&json!({"component":"Image", "id":"cover",
        "url":"asset://roomkit/city_1", "description":"Rome at dusk",
        "fit":"cover", "variant":"largeFeature"})));
}
