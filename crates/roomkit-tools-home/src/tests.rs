use super::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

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

fn lamp(id: u32, state: &str) -> Value {
    json!({"id":id, "displayName":"Desk lamp", "roomName":"Office","status":"ACTIVE",
        "capabilities":["Light","Switch","SwitchLevel"],
        "attributes":[{"name":"switch","value":state},{"name":"level","value":50}]})
}

#[test]
fn only_exact_targets_and_observed_levels_confirm() {
    let mut cmd = ControlHomeDeviceInput::new("set_level");
    cmd.device = Some("Desk lamp".to_owned());
    cmd.level = Some(50);
    let raw = |v: Value| json!({"devices":v}).to_string();
    let plan = control_plan(&cmd, &raw(json!([lamp(31, "off")]))).unwrap();
    assert_eq!(plan.get("method"), Some(&json!("hubitat_light_set")));
    assert_eq!(
        plan.get("arguments"),
        Some(&json!({"deviceId":31,"level":50,"on":true}))
    );
    let observe = |value| {
        control_observation(&cmd, &plan, &raw(json!([value])))
            .unwrap()
            .confirmed
    };
    assert!(observe(lamp(31, "on")));
    assert!(!observe(lamp(31, "off")));
    assert!(!observe(lamp(32, "on")));
    let mut stale = lamp(31, "on");
    stale["status"] = json!("INACTIVE");
    assert!(!observe(stale));
    assert!(control_plan(&cmd, &raw(json!([lamp(1, "on"), lamp(2, "on")]))).is_err());
    assert!(
        control_plan(
            &cmd,
            &json!({"devices":[lamp(1,"off")],"nextCursor":"more"}).to_string()
        )
        .is_err()
    );
    cmd.level = Some(101);
    assert!(control_input(cmd).is_err());
}

#[test]
fn groups_require_explicit_light_scope_and_matching_room() {
    let mut cmd = ControlHomeDeviceInput::new("off");
    let raw = json!({"devices":[lamp(1,"on"),lamp(2,"off")]}).to_string();
    cmd.room = Some("Office".into());
    assert!(control_plan(&cmd, &raw).is_err());
    cmd.all_lights = Some(true);
    let plan = control_plan(&cmd, &raw).unwrap();
    assert_eq!(plan.get("method"), Some(&json!("hubitat_room_turn_off")));
    assert_eq!(plan.get("arguments"), Some(&json!({"room":"Office"})));
    assert!(!control_observation(&cmd, &plan, &raw).unwrap().confirmed);
    cmd.room = Some("Bedroom".into());
    assert!(control_plan(&cmd, &raw).is_err());
    cmd.category = Some("switch".into());
    assert!(control_input(cmd).is_err());
}

#[derive(Debug, Default)]
struct CommandClient {
    sent: AtomicBool,
    checks: AtomicUsize,
    delayed: usize,
}

impl HubitatCommander for CommandClient {
    fn live_context<'a>(&'a self, args: Value, _: &'a CancellationToken) -> HomeFuture<'a, String> {
        Box::pin(async move {
            assert_eq!(args.get("query"), Some(&json!("Desk lamp")));
            let state = if self.sent.load(Ordering::SeqCst)
                && self.checks.fetch_add(1, Ordering::SeqCst) >= self.delayed
            {
                "on"
            } else {
                "off"
            };
            Ok(json!({"devices":[lamp(9876, state)]}).to_string())
        })
    }

    fn send<'a>(
        &'a self,
        method: &'a str,
        arguments: Value,
        _: &'a CancellationToken,
    ) -> HomeFuture<'a, ()> {
        Box::pin(async move {
            assert_eq!(method, "hubitat_turn_on");
            assert_eq!(arguments, json!({"deviceId":9876}));
            assert!(!self.sent.swap(true, Ordering::SeqCst));
            Ok(())
        })
    }
}

#[tokio::test]
async fn cancellation_prevents_writes_and_a_verified_command_returns_no_id() {
    let client = Arc::new(CommandClient::default());
    let backend = Arc::new(HubitatControlBackend::new(Arc::<CommandClient>::clone(
        &client,
    )));
    let tool = HomeControlTool::new(backend);
    let mut input = ControlHomeDeviceInput::new("on");
    input.device = Some("Desk lamp".into());
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        tool.control_home_device(input.clone(), &cancelled).await,
        Err(ToolError::Cancelled)
    ));
    assert!(!client.sent.load(Ordering::SeqCst));
    let result = tool
        .control_home_device(input, &CancellationToken::new())
        .await
        .unwrap();
    assert!(result.data.confirmed);
    assert!(!result.text.contains("9876"));
    assert_eq!(client.checks.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_late_report_is_checked_again_without_repeating_the_command() {
    let client = Arc::new(CommandClient {
        delayed: 1,
        ..Default::default()
    });
    let backend = HubitatControlBackend::new(Arc::<CommandClient>::clone(&client));
    let mut input = ControlHomeDeviceInput::new("on");
    input.device = Some("Desk lamp".into());
    let observed = backend
        .apply(&input, &CancellationToken::new())
        .await
        .unwrap();
    assert!(observed.confirmed);
    assert_eq!(client.checks.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn cancelling_after_dispatch_stops_verification() {
    let client = Arc::new(CommandClient {
        delayed: usize::MAX,
        ..Default::default()
    });
    let backend = HubitatControlBackend::new(Arc::<CommandClient>::clone(&client));
    let mut input = ControlHomeDeviceInput::new("on");
    input.device = Some("Desk lamp".into());
    let cancel = CancellationToken::new();
    let stop = async {
        tokio::task::yield_now().await;
        cancel.cancel();
    };
    let (result, ()) = tokio::join!(biased;backend.apply(&input,&cancel),stop);
    assert!(matches!(result, Err(ToolError::Cancelled)));
    assert!(client.sent.load(Ordering::SeqCst));
    assert_eq!(client.checks.load(Ordering::SeqCst), 1);
}

fn color_bulb(id: u32, mode: &str) -> Value {
    let mut row = lamp(id, "on");
    row["capabilities"] = json!([
        "Light",
        "Switch",
        "SwitchLevel",
        "ColorControl",
        "ColorTemperature"
    ]);
    row["attributes"] = json!([
        {"name":"switch","value":"on"},
        {"name":"level","value":"62","unit":"%"},
        {"name":"colorTemperature","value":"3000","unit":"°K"},
        {"name":"hue","value":"100","unit":"%"},
        {"name":"saturation","value":"100"},
        {"name":"colorMode","value":mode}
    ]);
    row
}

#[test]
fn the_matching_property_must_be_active_and_current() {
    let raw = |row: Value| json!({"devices":[row]}).to_string();
    let rgb = raw(color_bulb(5, "RGB"));
    let white = raw(color_bulb(5, "CT"));
    let mut cmd = ControlHomeDeviceInput::new("set_color");
    cmd.device = Some("Desk lamp".into());
    cmd.hue = Some(0);
    let plan = control_plan(&cmd, &rgb).unwrap();
    assert_eq!(
        plan.get("arguments"),
        Some(&json!({"deviceId":5,"on":true,"hue":0,"saturation":100}))
    );
    assert!(control_observation(&cmd, &plan, &rgb).unwrap().confirmed);
    assert!(!control_observation(&cmd, &plan, &white).unwrap().confirmed);
    let mut stale = color_bulb(5, "RGB");
    stale["status"] = json!("INACTIVE");
    let observation = control_observation(&cmd, &plan, &raw(stale)).unwrap();
    assert!(!observation.confirmed);
    let attrs = observation
        .snapshot
        .devices
        .first()
        .unwrap()
        .lighting
        .as_ref()
        .unwrap();
    assert!(attrs.color && attrs.tunable_white && attrs.dimmable);
    assert!(attrs.hue.is_none() && attrs.level.is_none() && attrs.kelvin.is_none());
    cmd.hue = Some(120);
    assert!(!control_observation(&cmd, &plan, &rgb).unwrap().confirmed);
    cmd.hue = None;
    cmd.action = "set_white".into();
    cmd.kelvin = Some(3000);
    let plan = control_plan(&cmd, &rgb).unwrap();
    assert!(!control_observation(&cmd, &plan, &rgb).unwrap().confirmed);
    assert!(control_observation(&cmd, &plan, &white).unwrap().confirmed);
    cmd.kelvin = Some(4000);
    assert!(!control_observation(&cmd, &plan, &white).unwrap().confirmed);
}

#[test]
fn each_target_must_support_the_requested_controls() {
    let mut cmd = ControlHomeDeviceInput::new("set_color");
    cmd.room = Some("Office".into());
    cmd.all_lights = Some(true);
    cmd.hue = Some(120);
    let mixed = json!({"devices":[color_bulb(1,"RGB"),lamp(2,"on")]}).to_string();
    assert!(control_plan(&cmd, &mixed).is_err());
    let colors = json!({"devices":[color_bulb(1,"RGB"),color_bulb(2,"CT")]}).to_string();
    let plan = control_plan(&cmd, &colors).unwrap();
    assert_eq!(plan.get("method"), Some(&json!("hubitat_room_light_set")));
    cmd.hue = None;
    cmd.action = "set_white".into();
    cmd.kelvin = Some(3000);
    assert!(control_plan(&cmd, &mixed).is_err());
    assert!(control_plan(&cmd, &colors).is_ok());
}
