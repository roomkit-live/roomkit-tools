//! Independent of the build host. No process, screen or permission required.
use super::*;
use crate::{
    ComputerActInput, ComputerAction, ComputerObservation, MAX_WINDOWS, capture::PixelSize,
};
use std::sync::atomic::{AtomicBool, AtomicUsize};

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

#[derive(Default)]
struct Fake {
    generations: AtomicU64,
    actions: AtomicUsize,
    acting: tokio::sync::Notify,
    captures: AtomicUsize,
    reads: AtomicUsize,
    moved: AtomicBool,
    denied: AtomicBool,
    wait: AtomicBool,
    entered: tokio::sync::Notify,
    stopped: tokio::sync::Notify,
}

impl Fake {
    fn driver(self: &Arc<Self>) -> NativeDriver {
        let platform = Arc::clone(self);
        NativeDriver::with_platform(Some(platform))
    }
    fn window(&self) -> Window {
        Window {
            target: Target {
                pid: 12,
                number: 34,
                started: (self.generations.load(Ordering::SeqCst), 0),
            },
            application: Some("Calculator".into()),
            title: "Result".into(),
            frame: [-120.0, 0.0, 100.0, 50.0],
        }
    }
}

impl Platform for Fake {
    fn windows(&self, _: &CancellationToken) -> Result<Vec<Window>> {
        Ok(vec![self.window()])
    }
    fn current(&self, _: Target) -> Result<Window> {
        Ok(self.window())
    }
    fn accessibility(&self, _: &Window, cancel: &CancellationToken) -> Result<(String, bool)> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.entered.notify_one();
        if self.wait.load(Ordering::SeqCst) {
            while !cancel.is_cancelled() {
                std::thread::park_timeout(Duration::from_millis(5));
            }
            self.stopped.notify_one();
            return Err(ToolError::Cancelled);
        }
        if self.denied.load(Ordering::SeqCst) {
            return Err(ToolError::AccessRefused("AX".into()));
        }
        Ok(("42".into(), false))
    }
    fn perform(
        &self,
        _: &Snapshot,
        _: &ComputerActInput,
        token: &CancellationToken,
    ) -> Result<Delivery> {
        self.actions.fetch_add(1, Ordering::SeqCst);
        self.acting.notify_one();
        if self.wait.load(Ordering::SeqCst) {
            while !token.is_cancelled() {
                std::thread::park_timeout(Duration::from_millis(5));
            }
            self.stopped.notify_one();
            return Err(ToolError::Cancelled);
        }
        Ok(Delivery::sent("Input accepted."))
    }
    fn capture(&self, _: &Window, _: &CancellationToken) -> Result<Vec<u8>> {
        self.captures.fetch_add(1, Ordering::SeqCst);
        if self.moved.load(Ordering::SeqCst) {
            self.generations.fetch_add(1, Ordering::SeqCst);
        }
        Ok(STANDARD.decode(PNG).unwrap())
    }
}

async fn select(driver: &NativeDriver) -> ComputerInspectWindowInput {
    let output = driver
        .list_windows(ComputerListWindowsInput {}, &CancellationToken::new())
        .await
        .unwrap();
    ComputerInspectWindowInput {
        window_id: output.data.windows[0].window_id.clone(),
        include_screenshot: false,
        coordinate_grid: false,
    }
}

#[tokio::test]
async fn handles_survive_refresh_but_never_cross_sessions_or_process_lifetimes() {
    let fake = Arc::new(Fake::default());
    let driver = fake.driver();
    let input = select(&driver).await;
    assert_eq!(select(&driver.clone()).await.window_id, input.window_id);
    let other = fake.driver();
    assert_ne!(select(&other).await.window_id, input.window_id);
    let token = CancellationToken::new();
    assert!(other.inspect_window(input.clone(), &token).await.is_err());
    fake.generations.fetch_add(1, Ordering::SeqCst);
    assert!(driver.inspect_window(input.clone(), &token).await.is_err());
    assert_ne!(select(&driver).await.window_id, input.window_id);
    assert!(driver.inspect_window(input, &token).await.is_err());
    assert_eq!(fake.reads.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn keyboard_handoff_needs_a_live_binding_and_never_sends_input() {
    let fake = Arc::new(Fake::default());
    let driver = fake.driver();
    let cancel = CancellationToken::new();
    let input = select(&driver).await;
    assert!(driver.keyboard_target(&cancel).await.is_err());
    driver.enable_control(&input.window_id).unwrap();
    fake.generations.fetch_add(1, Ordering::SeqCst);
    assert!(matches!(
        driver.keyboard_target(&cancel).await,
        Err(ToolError::UnsupportedResource(_))
    ));
    driver.stop();
    assert!(matches!(
        driver.keyboard_target(&cancel).await,
        Err(ToolError::Cancelled)
    ));
    assert_eq!(fake.actions.load(Ordering::SeqCst), 0);
    assert_eq!(fake.captures.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn pixels_are_opt_in_and_never_a_fallback_after_denial() {
    let fake = Arc::new(Fake::default());
    let driver = fake.driver();
    let mut input = select(&driver).await;
    let token = CancellationToken::new();
    let result = driver.inspect_window(input.clone(), &token).await.unwrap();
    assert_eq!(result.data.accessibility_tree, "42");
    assert!(result.data.screenshot.is_none());
    assert!(result.text.contains("x=-120"));
    input.coordinate_grid = true;
    assert!(matches!(
        driver.inspect_window(input.clone(), &token).await,
        Err(ToolError::InvalidInput(_))
    ));
    input.include_screenshot = true;
    fake.denied.store(true, Ordering::SeqCst);
    assert!(matches!(
        driver.inspect_window(input.clone(), &token).await,
        Err(ToolError::AccessRefused(_))
    ));
    assert_eq!(fake.captures.load(Ordering::SeqCst), 0);
    fake.denied.store(false, Ordering::SeqCst);
    let read = driver.inspect_window(input.clone(), &token).await.unwrap();
    assert_ne!(read.data.screenshot.unwrap().base64, PNG);
    assert!(!read.text.contains("iVBOR"));
    fake.moved.store(true, Ordering::SeqCst);
    assert!(matches!(
        driver.inspect_window(input, &token).await,
        Err(ToolError::UnsupportedResource(_))
    ));
}

#[tokio::test]
async fn dropping_a_read_or_cancelling_it_stops_the_native_worker() {
    let fake = Arc::new(Fake::default());
    let driver = fake.driver();
    fake.wait.store(true, Ordering::SeqCst);
    for explicitly in [true, false] {
        let token = CancellationToken::new();
        let job = {
            let input = select(&driver).await;
            let token = token.clone();
            let d = driver.clone();
            tokio::spawn(async move { d.inspect_window(input, &token).await })
        };
        tokio::time::timeout(Duration::from_secs(3), fake.entered.notified())
            .await
            .unwrap();
        if explicitly {
            token.cancel();
            assert!(matches!(job.await.unwrap(), Err(ToolError::Cancelled)));
        } else {
            job.abort();
            assert!(job.await.unwrap_err().is_cancelled());
        }
        tokio::time::timeout(Duration::from_secs(3), fake.stopped.notified())
            .await
            .unwrap();
    }
    assert_eq!(fake.captures.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn unavailable_read_only_or_cancelled() {
    let driver = NativeDriver::with_platform(None);
    assert!(!driver.is_available());
    let token = CancellationToken::new();
    assert!(matches!(
        driver
            .list_windows(ComputerListWindowsInput {}, &token)
            .await,
        Err(ToolError::UnsupportedResource(_))
    ));
    let action: ComputerActInput =
        serde_json::from_str(r#"{"window_id":"12:34","action":{"type":"press_key","key":"a"}}"#)
            .unwrap();
    assert!(matches!(
        NativeDriver::new().act(action, &token).await,
        Err(ToolError::UnsupportedResource(_))
    ));
    token.cancel();
    assert!(matches!(
        driver
            .list_windows(ComputerListWindowsInput {}, &token)
            .await,
        Err(ToolError::Cancelled)
    ));
}

#[test]
fn list_and_handle_table_are_bounded_together() {
    let fake = Arc::new(Fake::default());
    let driver = fake.driver();
    let mut windows = vec![fake.window(); MAX_WINDOWS + 1];
    for (i, w) in windows.iter_mut().enumerate() {
        w.target.number = u32::try_from(i).unwrap();
    }
    let out = driver.issue(windows).unwrap();
    assert!(out.data.truncated);
    assert_eq!(out.data.windows.len(), MAX_WINDOWS);
    assert_eq!(driver.session.handles.lock().unwrap().len(), MAX_WINDOWS);
    let mut big = fake.window();
    big.title = "é".repeat(MAX_TEXT);
    assert!(driver.issue(vec![big]).unwrap().data.truncated);
    assert!(driver.session.handles.lock().unwrap().is_empty());
}

#[derive(Clone)]
struct Node(&'static str, Vec<Self>);
impl tree::Element for Node {
    fn public_role(&self) -> Result<Option<String>> {
        Ok((self.0 != "secret").then(|| "AXText".into()))
    }
    fn labels(&self) -> Result<Vec<String>> {
        assert_ne!(self.0, "secret");
        Ok(vec![self.0.into()])
    }
    fn children(&self, _: usize) -> Result<(Vec<Self>, bool)> {
        assert_ne!(self.0, "secret");
        Ok((self.1.clone(), false))
    }
}

#[test]
fn secure_nodes_are_pruned_before_querying_labels_or_children() {
    let root = Node(
        "window",
        vec![
            Node("secret", vec![Node("invisible", vec![])]),
            Node("line\n2", vec![]),
        ],
    );
    let token = CancellationToken::new();
    let (tree, partial) = tree::read(root, &token).unwrap();
    assert!(!partial);
    assert_eq!(
        tree,
        "- [1] AXText \"window\"\n  - [2] AXText \"line\\n2\"\n"
    );
    let many = Node("window", (0..2048).map(|_| Node("entry", vec![])).collect());
    let (tree, partial) = tree::read(many, &token).unwrap();
    assert!(partial);
    assert_eq!(tree.lines().count(), 1024);
}

#[test]
fn traversal_bounds_depth_and_interrupts_before_querying_nodes() {
    let deep = (0..64).fold(Node("leaf", vec![]), |child, _| Node("group", vec![child]));
    let token = CancellationToken::new();
    let (tree, truncated) = tree::read(deep, &token).unwrap();
    assert!(truncated);
    assert_eq!(tree.lines().count(), 33);
    assert!(!tree.contains("leaf"));
    token.cancel();
    assert!(matches!(
        tree::read(Node("secret", vec![]), &token),
        Err(ToolError::Cancelled)
    ));
}

fn press(input: &ComputerInspectWindowInput) -> ComputerActInput {
    ComputerActInput {
        window_id: input.window_id.clone(),
        delivery_mode: None,
        observe: None,
        action: ComputerAction::PressKey {
            key: "tab".into(),
            modifiers: vec![],
        },
    }
}

#[tokio::test]
async fn control_requires_an_explicit_binding_and_a_new_read_per_action() {
    let fake = Arc::new(Fake::default());
    let driver = fake.driver();
    let input = select(&driver).await;
    let token = CancellationToken::new();
    driver.inspect_window(input.clone(), &token).await.unwrap();
    let mut action = press(&input);
    assert!(driver.act(action.clone(), &token).await.is_err());
    let other = select(&fake.driver()).await;
    assert!(driver.enable_control(&other.window_id).is_err());
    driver.enable_control(&input.window_id).unwrap();
    assert!(driver.clone().enable_control(&input.window_id).is_err());
    assert!(driver.act(action.clone(), &token).await.is_err());
    driver.inspect_window(input.clone(), &token).await.unwrap();
    assert!(matches!(
        driver.act(press(&other), &token).await,
        Err(ToolError::AccessRefused(_))
    ));
    assert_eq!(fake.actions.load(Ordering::SeqCst), 0);
    action.observe = Some(ComputerObservation::Tree);
    let receipt = driver.act(action.clone(), &token).await.unwrap();
    assert_eq!(receipt.data.effect.as_deref(), Some("unverifiable"));
    assert_eq!(receipt.data.observation.unwrap().accessibility_tree, "42");
    action.observe = None;
    let (first, second) = tokio::join!(
        driver.act(action.clone(), &token),
        driver.act(action, &token)
    );
    assert_ne!(first.is_ok(), second.is_ok());
    assert_eq!(fake.actions.load(Ordering::SeqCst), 2);
    driver.inspect_window(input.clone(), &token).await.unwrap();
    fake.generations.fetch_add(1, Ordering::SeqCst);
    assert!(driver.act(press(&input), &token).await.is_err());
    assert_eq!(fake.actions.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn focus_is_native_only_and_consumes_a_bound_observation() {
    let fake = Arc::new(Fake::default());
    let driver = fake.driver();
    let input = select(&driver).await;
    let token = CancellationToken::new();
    let mut request = press(&input);
    request.action = ComputerAction::FocusWindow {};
    assert!(request.action.clone().request().is_err());
    assert!(driver.act(request.clone(), &token).await.is_err());
    driver.enable_control(&input.window_id).unwrap();
    assert!(driver.act(request.clone(), &token).await.is_err());
    driver.inspect_window(input, &token).await.unwrap();
    request.delivery_mode = Some(crate::ComputerDeliveryMode::Background);
    assert!(driver.act(request.clone(), &token).await.is_err());
    request.delivery_mode = None;
    driver.act(request.clone(), &token).await.unwrap();
    assert!(driver.act(request, &token).await.is_err());
    assert_eq!(fake.actions.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn failed_follow_up_keeps_the_receipt_and_does_not_repeat_input() {
    let fake = Arc::new(Fake::default());
    let driver = fake.driver();
    let input = select(&driver).await;
    driver.enable_control(&input.window_id).unwrap();
    let token = CancellationToken::new();
    driver.inspect_window(input.clone(), &token).await.unwrap();
    let mut action = press(&input);
    action.observe = Some(ComputerObservation::Screenshot);
    fake.denied.store(true, Ordering::SeqCst);
    let result = driver.act(action.clone(), &token).await.unwrap();
    assert!(result.data.message.contains("Follow-up observation failed"));
    assert!(result.data.observation.is_none());
    assert!(driver.act(action, &token).await.is_err());
    assert_eq!(fake.actions.load(Ordering::SeqCst), 1);
    assert_eq!(fake.captures.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn stopping_all_clones_interrupts_active_and_queued_input_but_allows_reads() {
    let fake = Arc::new(Fake::default());
    let driver = fake.driver();
    let token = CancellationToken::new();
    let input = select(&driver).await;
    driver.enable_control(&input.window_id).unwrap();
    driver.inspect_window(input.clone(), &token).await.unwrap();
    fake.wait.store(true, Ordering::SeqCst);
    let stop = async {
        fake.acting.notified().await;
        driver.clone().stop();
        fake.stopped.notified().await;
    };
    let both = async {
        tokio::join!(
            driver.act(press(&input), &token),
            driver.act(press(&input), &token),
            stop
        )
    };
    let (active, queued, ()) = tokio::time::timeout(Duration::from_secs(3), both)
        .await
        .unwrap();
    assert!(matches!(active, Err(ToolError::Cancelled)));
    assert!(matches!(queued, Err(ToolError::Cancelled)));
    fake.wait.store(false, Ordering::SeqCst);
    driver.inspect_window(input.clone(), &token).await.unwrap();
    assert!(matches!(
        driver.act(press(&input), &token).await,
        Err(ToolError::Cancelled)
    ));
    assert_eq!(fake.actions.load(Ordering::SeqCst), 1);
}

#[test]
fn tree_identity_and_retina_points_are_local_to_the_observation() {
    let window = Fake::default().window();
    assert!(Snapshot::new(window.clone(), None, "").point(0, 0).is_err());
    let snapshot = Snapshot::new(
        window,
        Some(PixelSize {
            width: 200,
            height: 100,
        }),
        "[1] OK",
    );
    snapshot.check_tree("[1] OK").unwrap();
    assert!(snapshot.check_tree("[1] Cancel").is_err());
    let point = snapshot.point(0, 99).unwrap();
    assert!((point[0] + 119.75).abs() < f64::EPSILON && (point[1] - 49.75).abs() < f64::EPSILON);
    assert!(snapshot.point(200, 99).is_err());
    assert!(snapshot.point(199, 100).is_err());
}

#[test]
fn scroll_is_bounded_and_native_only() {
    let scroll = |delta_x, delta_y| ComputerAction::Scroll {
        x: 1,
        y: 1,
        delta_x,
        delta_y,
    };
    for (dx, dy) in [(0, 0), (0, 101), (-101, 0), (i32::MIN, 0)] {
        assert!(matches!(
            scroll(dx, dy).validate(),
            Err(ToolError::InvalidInput(_))
        ));
    }
    assert!(matches!(
        scroll(-100, 100).request(),
        Err(ToolError::UnsupportedResource(_))
    ));
}

#[tokio::test]
async fn cursor_feed_is_opt_in_bounded_shared_and_redacted() {
    let fake = Arc::new(Fake::default());
    let driver = fake.driver();
    let input = select(&driver).await;
    let token = CancellationToken::new();
    driver.enable_control(&input.window_id).unwrap();
    driver.inspect_window(input.clone(), &token).await.unwrap();
    let mut action = press(&input);
    action.action = ComputerAction::TypeText {
        text: "sensitive typing".into(),
    };
    action.observe = Some(ComputerObservation::Tree);
    driver.act(action.clone(), &token).await.unwrap();
    assert_eq!(driver.cursor_events(), Vec::<serde_json::Value>::new());
    driver.act(action, &token).await.unwrap();
    let events = driver.clone().cursor_events();
    assert_eq!(
        events,
        vec![serde_json::json!({
            "action":"type_text","phase":"sent","frame":[-120.0,0.0,100.0,50.0],
            "window":34,"point":null,
        })]
    );
    assert_eq!(driver.cursor_events(), Vec::<serde_json::Value>::new());
    let mut snapshot = Snapshot::new(fake.window(), None, "private text");
    snapshot.cursor = driver.session.cursor.get().cloned().map(|q| (q, "drag"));
    for i in 0..68 {
        snapshot.emit("move", Some([f64::from(i), 2.0]));
    }
    let events = driver.cursor_events();
    assert_eq!(events.len(), 64);
    assert_eq!(events[0]["point"][0], 4.0);
    assert_eq!(events[63]["point"][0], 67.0);
}
