//! Model status and structured renderer messages travel separately.
mod served;

use roomkit_ai::{Tool, ToolError, ToolResult};
use roomkit_tools_roomkit::{DismissUi, ShowUi, UpdateUi};
use roomkit_tools_ui::UiSession;
use serde_json::{from_value, json};

#[tokio::test]
async fn three_adapters_share_only_the_selected_session() {
    let session = UiSession::new("demo").unwrap();
    let show = ShowUi::new(session.clone());
    let update = UpdateUi::new(session.clone());
    let close = DismissUi::new(session);
    let input = json!({"components":[{"kind":"text","id":"root","text":"Hello"}]});
    assert_eq!(
        show.definition().parameters,
        UiSession::show_ui_definition().input_schema
    );
    assert!(show.definition().changes_state);
    assert!(matches!(
        show.handler("accept_action".into(), from_value(json!({})).unwrap())
            .await,
        Err(ToolError::UnservedToolCall(_))
    ));
    let (text, first) = served::call(&show, "show_ui", from_value(input).unwrap())
        .await
        .unwrap();
    assert!(matches!(text, ToolResult::Text(t) if t == "UI open (revision 1)."));
    assert_eq!(first["messages"][0]["createSurface"]["surfaceId"], "demo");
    let patch = json!({"revision":1,"components":[{"kind":"text","id":"root","text":"Hi"}]});
    let (_, second) = served::call(&update, "update_ui", from_value(patch).unwrap())
        .await
        .unwrap();
    assert_eq!(
        second["messages"][0]["updateComponents"]["components"][0]["text"],
        "Hi"
    );
    let (_, last) = served::call(
        &close,
        "dismiss_ui",
        from_value(json!({"revision":2})).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(last["messages"][0]["deleteSurface"]["surfaceId"], "demo");
}
