//! Explicit host input for a visually supervised foreground desktop.
//! No tool registration or remote endpoint is provided by this module.
use super::{Result, ax, events, stale};
use objc2_app_kit::{NSEvent, NSWorkspace};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGDisplayBounds, CGError, CGMainDisplayID, CGWarpMouseCursorPosition};
use std::time::Duration;

mod browser;

pub use ax::mouse::PointerHold;

fn external_pid(workspace: Option<i32>, focus: impl FnOnce() -> Option<i32>) -> Option<i32> {
    let external = |pid: &i32| *pid > 0 && *pid != std::process::id().cast_signed();
    workspace
        .filter(external)
        .or_else(|| focus().filter(external))
}

/// One input sent to the foreground session. Pointer coordinates are logical
/// points on the main display. The host must check the target and obtain consent.
#[derive(Debug)]
pub enum ForegroundInput<'a> {
    /// Move the physical cursor.
    Move((u32, u32)),
    /// Send a single left click.
    Click((u32, u32)),
    /// Open a context menu with a secondary click.
    RightClick((u32, u32)),
    /// Hold the primary mouse button for 650 ms at one point.
    LongPress((u32, u32)),
    /// Send two left clicks.
    DoubleClick((u32, u32)),
    /// Send three consecutive left clicks at one point.
    TripleClick((u32, u32)),
    /// Drag with the primary button between two main-display points.
    Drag {
        /// Point at which to press.
        from: (u32, u32),
        /// Point at which to release.
        to: (u32, u32),
    },
    /// Scroll in logical pixels on either or both axes.
    ScrollPixels {
        /// Target under the pointer.
        at: (u32, u32),
        /// Positive to the right.
        dx: i32,
        /// Positive down.
        dy: i32,
    },
    /// Scroll vertically, positive down.
    Scroll((u32, u32), i32),
    /// Press one ANSI key with the given modifiers.
    Press(&'a str, &'a [String]),
    /// Open an HTTP(S) address in the default browser.
    OpenUrl(&'a str),
    /// Open a search in the default browser. The host selects the endpoint.
    WebSearch {
        /// HTTPS search endpoint without a query or fragment.
        endpoint: &'a str,
        /// Plain text encoded as one `q` parameter.
        query: &'a str,
    },
    /// Go back only when a known browser has keyboard focus.
    BrowserBack,
    /// Insert Unicode text.
    Text(&'a str),
}
impl ForegroundInput<'_> {
    /// Validate an address or search before presenting it for review.
    /// Dispatch repeats this check before opening the default browser.
    ///
    /// # Errors
    /// Refuses non-web schemes, credentials and invalid search parameters.
    pub fn validate_navigation(&self) -> Result<()> {
        match self {
            Self::OpenUrl(raw) => browser::address(raw).map(drop),
            Self::WebSearch { endpoint, query } => browser::search(endpoint, query).map(drop),
            Self::BrowserBack => Ok(()),
            Self::Move(_)
            | Self::Click(_)
            | Self::RightClick(_)
            | Self::LongPress(_)
            | Self::DoubleClick(_)
            | Self::TripleClick(_)
            | Self::Drag { .. }
            | Self::ScrollPixels { .. }
            | Self::Scroll(..)
            | Self::Press(..)
            | Self::Text(_) => Err(roomkit_tools_core::ToolError::InvalidInput(
                "Expected a browser request.".into(),
            )),
        }
    }

    /// Whether this foreground process is a supported browser with keyboard focus.
    #[must_use]
    pub fn focused_browser(pid: i32) -> bool {
        browser::focused(pid)
    }

    /// Parse a shortcut such as `cmd+shift+d` into modifiers and one key.
    ///
    /// # Errors
    /// Rejects duplicate or unknown modifiers, missing keys and key sequences.
    pub fn parse_shortcut(shortcut: &str) -> Result<(Vec<String>, String)> {
        events::parse_shortcut(shortcut)
    }

    /// Current logical main-display point, or `None` on another display.
    #[must_use]
    pub fn pointer_position() -> Option<(u32, u32)> {
        ax::mouse::current_point()
    }

    /// Identify the external foreground process for capture and dispatch.
    /// When a panel takes focus without activating an external app, use the
    /// owner of keyboard focus. The PID only guards desktop continuity.
    #[must_use]
    pub fn foreground_pid() -> Option<i32> {
        let workspace = NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .map(|app| app.processIdentifier());
        external_pid(workspace, ax::focused_pid)
    }

    /// Check posting access, foreground identity, modifiers, Escape and
    /// mouse buttons for an external desktop driver. After pointer travel,
    /// pass the planned destination to reject manual displacement.
    ///
    /// # Errors
    /// Rejects user interference, changed focus or unavailable display bounds.
    pub fn check_ready(pid: i32, at: Option<(u32, u32)>) -> Result<(u32, u32)> {
        if pid <= 0 || Self::foreground_pid() != Some(pid) {
            return Err(stale());
        }
        ax::mouse::check_input(at)?;
        let size = CGDisplayBounds(CGMainDisplayID()).size;
        if !(size.width > 0. && size.height > 0.) {
            return Err(stale());
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "positive main display dimensions in whole logical points"
        )]
        Ok((size.width as u32, size.height as u32))
    }

    /// Deliver the gesture while the named app is frontmost. The host must
    /// verify the actual target, including system panels above that app.
    ///
    /// # Errors
    /// Rejects changed targets, local input and unsupported keys. A failure
    /// may follow partial delivery. Never automatically retry the gesture.
    pub fn send(self, pid: i32, still_target: impl Fn() -> bool) -> Result<()> {
        if let Some(mut hold) = self.begin(pid, still_target)? {
            while !hold.poll()? {
                std::thread::sleep(Duration::from_millis(8));
            }
        }
        Ok(())
    }

    /// Start one gesture. A long press returns a guard for the host event loop.
    /// Poll it each frame until completion or drop it to release immediately.
    /// All other inputs complete synchronously and return `None`.
    ///
    /// # Errors
    /// Uses the same checks and partial delivery rules as [`Self::send`].
    pub fn begin(self, pid: i32, still_target: impl Fn() -> bool) -> Result<Option<PointerHold>> {
        let verify = || {
            if pid <= 0 || !still_target() || Self::foreground_pid() != Some(pid) {
                return Err(stale());
            }
            Ok(())
        };
        verify()?;
        match self {
            Self::Move(p) => ax::mouse::foreground(p, 0, 0, verify),
            Self::Click(p) => ax::mouse::foreground(p, 1, 0, verify),
            Self::RightClick(p) => ax::mouse::right_click(p, verify),
            Self::LongPress(p) => return PointerHold::begin(p, pid, verify).map(Some),
            Self::DoubleClick(p) => ax::mouse::foreground(p, 2, 0, verify),
            Self::TripleClick(p) => ax::mouse::foreground(p, 3, 0, verify),
            Self::Drag { from, to } => ax::mouse::drag(from, to, pid, verify),
            Self::ScrollPixels { at, dx, dy } => ax::mouse::scroll_pixels(at, dx, dy, verify),
            Self::Scroll(p, lines) => ax::mouse::foreground(p, 0, lines, verify),
            Self::Press(key, mods) => events::foreground(Some((key, mods)), "", verify),
            Self::OpenUrl(raw) => browser::open(&browser::address(raw)?, verify),
            Self::WebSearch { endpoint, query } => {
                browser::open(&browser::search(endpoint, query)?, verify)
            }
            Self::BrowserBack => browser::back(pid, verify),
            Self::Text(text) => events::foreground(None, text, verify),
        }?;
        Ok(None)
    }
}

#[test]
fn a_focused_panel_can_supply_a_missing_external_foreground() {
    let host = std::process::id().cast_signed();
    let panel = host + 1;
    assert_eq!(external_pid(None, || Some(panel)), Some(panel));
    assert_eq!(external_pid(Some(host), || Some(panel)), Some(panel));
    assert_eq!(external_pid(Some(host), || Some(host)), None);
    assert_eq!(external_pid(None, || None), None);
    assert_eq!(
        external_pid(Some(panel), || panic!("unneeded AX query")),
        Some(panel)
    );
}

#[test]
fn rejects_invalid_or_revoked_host_before_native_input() {
    assert!(ForegroundInput::Click((1, 1)).send(-1, || true).is_err());
    assert!(
        ForegroundInput::RightClick((1, 1))
            .send(-1, || true)
            .is_err()
    );
    assert!(
        ForegroundInput::LongPress((1, 1))
            .begin(1, || false)
            .is_err()
    );
    for action in [
        ForegroundInput::Text("test"),
        ForegroundInput::OpenUrl("https://example.org"),
        ForegroundInput::BrowserBack,
        ForegroundInput::WebSearch {
            endpoint: "https://example.org",
            query: "test",
        },
        ForegroundInput::TripleClick((1, 2)),
        ForegroundInput::Drag {
            from: (1, 2),
            to: (3, 4),
        },
        ForegroundInput::ScrollPixels {
            at: (1, 2),
            dx: 40,
            dy: 0,
        },
    ] {
        assert!(action.send(1, || false).is_err());
    }
}

/// Only constructed by the writer *after* approval and visual checks. Warp
/// intermediate positions without synthesizing clicks or hover events. The
/// actual input driver checks the final position before pressing a button.
#[derive(Debug)]
pub struct PointerTravel {
    origin: CGPoint,
    previous: CGPoint,
    start: std::time::Instant,
}
impl PointerTravel {
    // Short hops still get intermediate positions. A full-screen move
    // stays under 60 ms of interpolation after the checks have passed.
    fn duration(distance: f64) -> Duration {
        Duration::from_secs_f64((28. + (distance / 25.).round().min(32.)) / 1000.)
    }

    /// Move one frame along the route, returning true when ready for delivery.
    ///
    /// # Errors
    /// Stops on manual input, an invalid destination or a failed warp.
    pub fn advance(travel: &mut Option<Self>, (x, y): (u32, u32)) -> Result<bool> {
        let size = CGDisplayBounds(CGMainDisplayID()).size;
        if f64::from(x) >= size.width || f64::from(y) >= size.height {
            return Err(stale());
        }
        if NSEvent::pressedMouseButtons() != 0 {
            return Err(stale());
        }
        let mut mouse = NSEvent::mouseLocation();
        mouse.y = CGDisplayBounds(CGMainDisplayID()).size.height - mouse.y;
        let route = travel.get_or_insert_with(|| Self {
            origin: mouse,
            previous: mouse,
            start: std::time::Instant::now(),
        });
        if (mouse.x - route.previous.x).hypot(mouse.y - route.previous.y) > 8. {
            return Err(stale());
        }
        let (dx, dy) = (f64::from(x) - route.origin.x, f64::from(y) - route.origin.y);
        let distance = dx.hypot(dy);
        let t = route.start.elapsed().as_secs_f64() / Self::duration(distance).as_secs_f64();
        if t >= 1. || distance < 12. {
            return Ok(true);
        }
        let ease = t * t * (3. - 2. * t);
        let point = CGPoint::new(route.origin.x + dx * ease, route.origin.y + dy * ease);
        if CGWarpMouseCursorPosition(point) != CGError::Success {
            return Err(stale());
        }
        route.previous = point;
        Ok(false)
    }
}
#[test]
fn pointer_travel_is_shorter_for_nearby_controls_and_bounded() {
    assert_eq!(PointerTravel::duration(12.), Duration::from_millis(28));
    assert!(PointerTravel::duration(80.) < PointerTravel::duration(400.));
    assert!(PointerTravel::duration(400.) < PointerTravel::duration(980.));
    assert_eq!(PointerTravel::duration(4500.), Duration::from_millis(60));
}
