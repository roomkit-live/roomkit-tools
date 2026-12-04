//! Opt-in integration against a desktop selected by the person running the test.
use roomkit_tools_computer_use::{
    ComputerBackend, ComputerInspectWindowInput, ComputerInspectWindowTool,
    ComputerListWindowsInput, ComputerListWindowsTool, CuaDriver,
};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[tokio::test]
#[ignore = "requires an accessible desktop with an open window"]
async fn inspect_a_real_window() {
    let command = std::env::var("CUA_TEST_PROGRAM").unwrap_or_else(|_| "cua-driver".into());
    let args = std::env::var("CUA_TEST_ARGS").map_or_else(
        |_| vec!["mcp".into()],
        |s| serde_json::from_str(&s).unwrap(),
    );
    let title = std::env::var("CUA_TEST_WINDOW_TITLE").expect("select a test window title");
    let backend: Arc<dyn ComputerBackend> = Arc::new(CuaDriver::new(command, args));
    let cancel = CancellationToken::new();
    let windows = ComputerListWindowsTool::new(Arc::clone(&backend))
        .call(ComputerListWindowsInput {}, &cancel)
        .await
        .unwrap();
    let window = windows
        .data
        .windows
        .iter()
        .find(|w| w.title.contains(&title))
        .expect("test window must exist");
    let inspect = ComputerInspectWindowTool::new(backend);
    for include_screenshot in [false, true] {
        let observation = inspect
            .call(
                ComputerInspectWindowInput {
                    window_id: window.window_id.clone(),
                    include_screenshot,
                    coordinate_grid: false,
                },
                &cancel,
            )
            .await
            .unwrap();
        assert_ne!(observation.text, "");
        assert_eq!(observation.data.screenshot.is_some(), include_screenshot);
        assert!(!observation.text.contains("iVBORw0K"));
        if let Ok(expected) = std::env::var("CUA_TEST_EXPECT_TEXT") {
            assert!(observation.text.contains(&expected));
        }
    }
}
