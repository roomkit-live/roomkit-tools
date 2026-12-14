use super::*;
use serde_json::{Value, json};

#[derive(Debug)]
struct Reader;

impl HubitatReader for Reader {
    fn live_context<'a>(
        &'a self,
        args: Value,
        _cancel: &'a CancellationToken,
    ) -> HomeFuture<'a, String> {
        Box::pin(async move {
            assert_eq!(args.get("room"), Some(&json!("Kitchen")));
            assert_eq!(args.get("capability"), Some(&json!("Light")));
            assert_eq!(args.get("onlyOn"), Some(&json!(true)));
            assert_eq!(args.get("pageSize"), Some(&json!(18)));
            assert!(args.get("command").is_none());
            Ok(json!({"devices":[{"displayName":"Desk lamp","status":"ACTIVE","deviceNetworkId":"private-id","attributes":[
                {"name":"level","value":"60","unit":"%"},
                {"name":"switch","value":"on"},{"name":"secret","value":"private-key"}]}],"nextCursor":"opaque"}).to_string())
        })
    }
}

#[tokio::test]
async fn reads_only_selected_states_and_reports_more() {
    let tool = HomeStatusTool::new(Arc::new(HubitatMcpBackend::new(Arc::new(Reader))));
    let query = GetHomeStatusInput {
        room: Some(" Kitchen ".into()),
        category: Some("Light".into()),
        only_on: Some(true),
        device: None,
    };
    let cancel = CancellationToken::new();
    let out = tool.get_home_status(query.clone(), &cancel).await.unwrap();
    let first = out.data.devices.first().unwrap();
    assert_eq!(first.state, "on");
    assert_eq!(first.detail.as_deref(), Some("level 60%"));
    assert!(out.data.truncated);
    assert!(!out.text.contains("private-") && !out.text.contains("opaque"));
    cancel.cancel();
    assert!(matches!(
        tool.get_home_status(query, &cancel).await,
        Err(ToolError::Cancelled)
    ));
}

#[test]
fn does_not_infer_state_from_connectivity() {
    let input = GetHomeStatusInput::default();
    let data=parse_hubitat(&input,r#"{"devices":[{"label":"Lamp","status":"ACTIVE","attributes":[]},{"label":"Old","status":"INACTIVE","attributes":[{"name":"switch","value":"on"}]}]}"#).unwrap();
    assert_eq!(data.devices.first().unwrap().state, "Unknown");
    assert_eq!(data.devices.last().unwrap().state, "on (stale)");
    assert!(parse_hubitat(&input, "{}").is_err());
    assert!(
        parse_hubitat(&input, r#"{"devices":[]}"#)
            .unwrap()
            .devices
            .is_empty()
    );
    assert!(
        home_query(GetHomeStatusInput {
            category: Some("command".into()),
            ..Default::default()
        })
        .is_err()
    );
}
