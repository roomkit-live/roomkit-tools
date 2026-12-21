use super::*;
use crate::MAX_WINDOWS;
use serde_json::json;

fn response(state: Value, content: Vec<Value>) -> CallToolResult {
    let mut result = CallToolResult::structured(state);
    result.content = serde_json::from_value(Value::Array(content)).unwrap();
    result
}

fn inspect_input(capture: bool) -> ComputerInspectWindowInput {
    ComputerInspectWindowInput {
        window_id: "12:34".into(),
        include_screenshot: capture,
        coordinate_grid: false,
    }
}

#[test]
fn listing_exposes_handles_and_reports_clipping() {
    let windows =
        vec![json!({"window_id":34,"pid":12,"app_name":"Editor","title":"draft"}); MAX_WINDOWS + 1];
    let list = driver_windows(response(json!({"windows":windows}), vec![])).unwrap();
    assert_eq!(list.data.windows.len(), MAX_WINDOWS);
    assert!(list.data.truncated);
    let first = list.data.windows.first().unwrap();
    assert_eq!(first.window_id, "12:34");
    assert_eq!(window_key(&first.window_id).unwrap(), (12, 34));
    assert!(window_key("nonnumeric").is_err());
}

#[test]
fn observation_checks_window_and_capture_choice() {
    let state = json!({"pid":12,"window_id":34,"tree_markdown":"selected: draft"});
    let unexpected = json!({"type":"image","mimeType":"image/png","data":"bad image"});
    let read = observation(
        inspect_input(false),
        (12, 34),
        response(state.clone(), vec![unexpected]),
    )
    .unwrap();
    assert_eq!(read.text, "selected: draft");
    assert!(read.data.screenshot.is_none());
    assert!(
        observation(
            inspect_input(true),
            (12, 34),
            response(state.clone(), vec![])
        )
        .is_err()
    );
    assert!(observation(inspect_input(false), (12, 35), response(state, vec![])).is_err());
}

#[test]
fn screenshot_geometry_and_partial_tree_reach_model_text() {
    let state = json!({"pid":12,"window_id":34,"tree_markdown":"window","elements_complete":false,
        "window_bounds":{"x":100,"y":56,"width":150,"height":215}});
    // The encoded screenshot can have more pixels than there are desktop units.
    let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    header.extend(300u32.to_be_bytes());
    header.extend(430u32.to_be_bytes());
    let image = json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(&header)});
    let result = observation(inspect_input(true), (12, 34), response(state, vec![image])).unwrap();
    assert!(
        result
            .text
            .contains("300 x 430 pixels (x=0..299, y=0..429)")
    );
    assert!(result.text.contains("x=100, y=56, width=150, height=215"));
    assert!(result.text.contains("Partial accessibility tree"));
    assert_eq!(result.data.accessibility_tree, "window");
}

#[test]
fn last_pixel_is_valid_and_off_window_drag_names_the_current_bounds() {
    let size =
        PixelSize::reported(&json!({"screenshot_width":300,"screenshot_height":400})).unwrap();
    assert!(
        size.check_points(&object(json!({"x":299,"y":399})).unwrap())
            .is_ok()
    );
    let error = size
        .check_points(&object(json!({"from_x":1,"from_y":2,"to_x":270,"to_y":405})).unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("(270, 405)"));
    assert!(error.to_string().contains("x=0..299, y=0..399"));
}

#[test]
fn long_tree_is_clipped_on_a_character_boundary() {
    let tree = format!("{}é", "x".repeat(MAX_TEXT - 1));
    let state = json!({"pid":12,"window_id":34,"tree_markdown":tree});
    let read = observation(inspect_input(false), (12, 34), response(state, vec![])).unwrap();
    assert!(read.data.truncated);
    assert_eq!(read.data.accessibility_tree.len(), MAX_TEXT - 1);
}

#[tokio::test]
async fn cancelled_call_does_not_start_driver() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let driver = CuaDriver::new("unavailable-test-driver".into(), vec![]);
    assert!(!driver.is_available());
    let binary = std::env::current_exe().expect("test executable");
    assert!(CuaDriver::new(binary.display().to_string(), vec![]).is_available());
    assert!(matches!(
        driver
            .list_windows(ComputerListWindowsInput {}, &cancel)
            .await,
        Err(ToolError::Cancelled)
    ));
}

#[test]
fn scroll_maps_signed_lines_without_splitting_or_clamping() {
    let scroll = |delta_x, delta_y| {
        crate::ComputerAction::Scroll {
            x: 7,
            y: 6,
            delta_x,
            delta_y,
        }
        .request()
    };
    for (x, y, direction) in [
        (50, 0, "left"),
        (-50, 0, "right"),
        (0, 50, "up"),
        (0, -50, "down"),
    ] {
        let (tool, fields) = scroll(x, y).unwrap();
        assert_eq!(tool, "scroll");
        assert_eq!(
            fields,
            json!({"x":7,"y":6,"by":"line","amount":50,"direction":direction})
        );
    }
    for (x, y) in [(1, -1), (0, -51), (51, 0)] {
        assert!(matches!(
            scroll(x, y),
            Err(ToolError::UnsupportedResource(_))
        ));
    }
}

#[test]
fn invalid_window_targets_and_conflicting_focus_receipts_are_not_successes() {
    for id in ["0:1", "1:0", "4294967296:1", "desktop:primary"] {
        assert!(window_key(id).is_err());
    }
    let reply = response(json!({"window_id":35,"summary":"Focused."}), vec![]);
    let (effect, message) = window_receipt(&reply, (12, 34), "bring_to_front", false);
    assert_eq!(effect.as_deref(), Some("unverifiable"));
    assert!(message.contains("different focus target"));
}

#[tokio::test]
async fn pre_cancelled_display_never_launches_a_process() {
    let driver = CuaDriver::new("unavailable-test-driver".into(), vec![]);
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(matches!(
        driver.capture_desktop(&cancel).await,
        Err(ToolError::Cancelled)
    ));
    assert!(matches!(
        driver.act_desktop(1, json!({}), &cancel).await,
        Err(ToolError::Cancelled)
    ));
}
