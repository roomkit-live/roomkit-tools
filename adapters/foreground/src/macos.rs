//! macOS, through the embedded Cua Driver and RoomKit's native desktop APIs.
//! Capture needs macOS 14.
use crate::{
    Access, AppId, Capability, DesktopWindow, Error, ForegroundBackend, Frame, FrameReader, Host,
    Labels, NextKey, Ongoing, Permit, Point, Result, Surfaces, Travel, gestures::Gesture,
    typing::Typing,
};
use objc2::{MainThreadMarker, rc::autoreleasepool};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWorkspace,
};
use objc2_core_graphics::{
    CGEventFlags, CGEventSource, CGEventSourceStateID, CGMouseButton, CGPreflightPostEventAccess,
    CGPreflightScreenCaptureAccess, CGRequestPostEventAccess, CGRequestScreenCaptureAccess,
};
use roomkit_tools_computer_use::{
    DesktopWindow as NativeWindow, ForegroundInput, PointerHold, PointerTravel,
    desktop::{self, inspect},
};
use roomkit_tools_core::ToolError;
use roomkit_tools_cua::{DRIVER, Drawing, TextInput};
use std::cell::Cell;

/// The Mac's main display, with input delivered by Cua.
#[derive(Clone, Debug)]
pub struct CuaForeground {
    host: Host,
}

impl CuaForeground {
    /// Nothing is read, asked or started yet.
    ///
    /// # Errors
    /// None on this system.
    pub fn new(host: Host) -> std::io::Result<Self> {
        Ok(Self { host })
    }

    // The driver's error names the operation only, never the input.
    fn failed(&self, gesture: &'static str, refused: bool, error: &ToolError) -> Error {
        self.host.trace(format_args!(
            "input · failed kind={gesture} refused={refused} driver={error}"
        ));
        if refused {
            Error::Refused
        } else if !CGPreflightPostEventAccess() {
            Error::AccessDenied
        } else {
            stopped(gesture, error, local_input())
        }
    }
}

/// Why an input stopped. `held` tells whether the user holds a key or a button.
fn stopped(gesture: &str, error: &ToolError, held: bool) -> Error {
    // An I/O error comes from the delivery itself, and the key held may be its
    // own. Every other error comes from a check made before the delivery.
    if held && !matches!(error, ToolError::Io { .. }) {
        Error::LocalInput
    } else if matches!(gesture, "type" | "press") {
        Error::Keyboard
    } else {
        Error::Input
    }
}

// The keys and buttons that make the driver's checks refuse an input. A click
// on the host's stop button is one of them: the press ends a text before the
// host receives the click.
fn local_input() -> bool {
    const ESCAPE: u16 = 53;
    let state = CGEventSourceStateID::HIDSystemState;
    let modifiers = CGEventFlags::MaskControl
        | CGEventFlags::MaskAlternate
        | CGEventFlags::MaskCommand
        | CGEventFlags::MaskShift;
    [
        CGMouseButton::Left,
        CGMouseButton::Right,
        CGMouseButton::Center,
    ]
    .into_iter()
    .any(|button| CGEventSource::button_state(state, button))
        || CGEventSource::key_state(state, ESCAPE)
        || CGEventSource::flags_state(state).intersects(modifiers)
}

fn foreground() -> Option<AppId> {
    // A worker thread has no pool of its own, and hosts ask often.
    autoreleasepool(|_| ForegroundInput::foreground_pid())
}

fn activate(target: &NSRunningApplication) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    if target.isTerminated() || foreground().is_some() {
        return false;
    }
    NSApplication::sharedApplication(mtm).yieldActivationToApplication(target);
    target.activateWithOptions(NSApplicationActivationOptions::empty())
}

// AppKit gives an empty title to a button that only shows an icon.
fn named(labels: Option<Vec<String>>) -> Labels {
    let Some(mut names) = labels else {
        return Labels::unanswered();
    };
    names.retain(|name| !name.trim().is_empty());
    Labels::known(names)
}

fn portable(window: NativeWindow) -> DesktopWindow {
    let NativeWindow {
        owner,
        id,
        left,
        top,
        right,
        bottom,
    } = window;
    DesktopWindow {
        owner,
        id,
        left,
        top,
        right,
        bottom,
    }
}

fn native(window: &DesktopWindow) -> NativeWindow {
    let &DesktopWindow {
        owner,
        id,
        left,
        top,
        right,
        bottom,
    } = window;
    NativeWindow {
        owner,
        id,
        left,
        top,
        right,
        bottom,
    }
}

impl ForegroundBackend for CuaForeground {
    fn driver(&self) -> &'static str {
        DRIVER
    }

    fn access(&self) -> Access {
        Access {
            screen: CGPreflightScreenCaptureAccess(),
            input: CGPreflightPostEventAccess(),
            ..Access::default()
        }
    }

    fn request_access(&self, capability: Capability) {
        let (allowed, pane) = match capability {
            Capability::Screen => (CGRequestScreenCaptureAccess(), "Privacy_ScreenCapture"),
            Capability::Input => (CGRequestPostEventAccess(), "Privacy_Accessibility"),
        };
        if !allowed {
            // macOS shows its own dialog only once.
            let _ = std::process::Command::new("/usr/bin/open")
                .arg(format!(
                    "x-apple.systempreferences:com.apple.preference.security?{pane}"
                ))
                .env_clear()
                .status();
        }
    }

    fn foreground(&self) -> Option<AppId> {
        foreground()
    }

    fn application_name(&self, app: AppId) -> Option<String> {
        autoreleasepool(|_| {
            let running = NSRunningApplication::runningApplicationWithProcessIdentifier(app)?;
            Some(running.localizedName()?.to_string())
        })
    }

    fn keyboard_owner(&self) -> Option<AppId> {
        inspect::focused_pid()
    }

    fn restore(&self, app: Option<AppId>) {
        if let Some(target) =
            app.and_then(NSRunningApplication::runningApplicationWithProcessIdentifier)
        {
            activate(&target);
        }
    }

    // Ask the running desktop to take focus without opening a window, launching
    // another process, or guessing which background document to bring forward.
    fn restore_desktop(&self) -> bool {
        let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(
            objc2_foundation::ns_string!("com.apple.finder"),
        );
        apps.count() == 1 && activate(&apps.objectAtIndex(0))
    }

    fn exited(&self, app: AppId) -> bool {
        inspect::application_exited(app)
    }

    fn has_modal_dialog(&self, app: AppId) -> bool {
        inspect::has_modal_dialog(app)
    }

    fn tab_held(&self) -> bool {
        const TAB: u16 = 48;
        CGEventSource::key_state(CGEventSourceStateID::HIDSystemState, TAB)
    }

    fn reduced_motion(&self) -> bool {
        reduced_motion()
    }

    fn reader(&self) -> Box<dyn FrameReader> {
        Box::new(Reader(self.host.clone()))
    }

    fn labels_at(&self, point: Point) -> Labels {
        named(inspect::control_labels(point))
    }

    fn focused_labels(&self) -> Labels {
        Labels {
            secure: inspect::focused_secure(),
            ..named(inspect::focused_labels())
        }
    }

    fn focused_text(&self) -> Option<bool> {
        inspect::focused_text()
    }

    fn system_item(&self, point: Point) -> Option<u64> {
        inspect::menu_bar_item(point)
    }

    fn panel_hit(&self, point: Point) -> Option<(AppId, Option<u64>)> {
        inspect::panel_hit(point)
    }

    fn close_owner(&self, point: Point) -> Option<AppId> {
        inspect::close_owner(point)
    }

    fn sheet_button(
        &self,
        point: Point,
        windows: &[DesktopWindow],
    ) -> Option<(DesktopWindow, u64)> {
        let windows: Vec<_> = windows.iter().map(native).collect();
        let (window, button) = inspect::sheet_button(point, &windows)?;
        Some((portable(window), button))
    }

    fn quit_menu_item(&self, app: AppId, point: Point) -> bool {
        inspect::quit_menu_item(app, point)
    }

    fn travel(&self, to: Point) -> Box<dyn Travel> {
        Box::new(Route { to, travel: None })
    }

    fn begin(
        &self,
        gesture: &Gesture,
        app: AppId,
        still_target: &dyn Fn() -> bool,
    ) -> Result<Option<Box<dyn Ongoing>>> {
        // Keep the host's refusal. Asking again after the driver returned can
        // lose it, if the foreground has already come back.
        let refused = Cell::new(false);
        let check = || {
            let current = still_target();
            refused.set(!current);
            current
        };
        let started: std::result::Result<Option<Box<dyn Ongoing>>, ToolError> = match gesture {
            Gesture::Type { text } => TextInput::open(text, app, check).map(|input| {
                Some(Box::new(Text {
                    backend: self.clone(),
                    typing: Typing::new(text, TextInput::MAX_CHUNK),
                    input,
                }) as _)
            }),
            Gesture::Draw { .. } => Drawing::begin(gesture, app, check)
                .map(|drawing| Some(Box::new(Stroke(drawing)) as _)),
            _ => roomkit_tools_cua::begin(gesture, app, check)
                .map(|hold| hold.map(|hold| Box::new(Hold(hold)) as _)),
        };
        started.map_err(|error| self.failed(gesture.kind(), refused.get(), &error))
    }
}

fn reduced_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

struct Reader(Host);

impl FrameReader for Reader {
    fn capture(&mut self, app: AppId) -> Result<Frame> {
        // ScreenCaptureKit uses autoreleased objects. Never retain a pool
        // across the captures of a long-lived thread.
        let frame = autoreleasepool(|_| desktop::capture(app))
            .map_err(|error| self.0.failed("video", error, Error::Capture))?;
        let list = |windows: Vec<_>| windows.into_iter().map(portable).collect();
        Ok(Frame {
            keyboard_owner: frame.keyboard_owner,
            display: None,
            pixels: frame.pixels,
            surfaces: Surfaces::Listed,
            windows: list(frame.windows),
            background: list(frame.background),
            panels: list(frame.panels),
        })
    }
}

struct Route {
    to: Point,
    travel: Option<PointerTravel>,
}

impl Travel for Route {
    fn advance(&mut self) -> Result<bool> {
        if reduced_motion() {
            return Ok(true);
        }
        PointerTravel::advance(&mut self.travel, self.to).map_err(|_| Error::PointerMoved)
    }
}

struct Hold(PointerHold);

impl Ongoing for Hold {
    fn poll(&mut self, _: &dyn Fn(NextKey) -> Permit) -> Result<bool> {
        self.0.poll().map_err(|_| Error::Interrupted)
    }
}

struct Stroke(Drawing);

impl Ongoing for Stroke {
    // The application under the first point receives the whole stroke, and the
    // drawing itself checks the foreground.
    fn poll(&mut self, _: &dyn Fn(NextKey) -> Permit) -> Result<bool> {
        self.0.poll(|| true).map_err(|_| Error::Interrupted)
    }
}

struct Text {
    backend: CuaForeground,
    typing: Typing,
    input: TextInput,
}

impl Ongoing for Text {
    fn poll(&mut self, permit: &dyn Fn(NextKey) -> Permit) -> Result<bool> {
        let Self {
            backend,
            typing,
            input,
        } = self;
        typing.poll(permit, |part| {
            // The host has just checked the target. The driver still checks the
            // foreground, protected prompts and local input.
            input
                .commit(part, || true)
                .map_err(|error| backend.failed("type", false, &error))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_graphics::{CGDisplayBounds, CGMainDisplayID};

    #[test]
    fn a_refused_target_sends_nothing_and_keeps_the_reason() {
        let backend = CuaForeground::new(Host::test()).unwrap();
        for gesture in [
            Gesture::Click { x: 0, y: 0 },
            Gesture::LongPress { x: 0, y: 0 },
            Gesture::Draw {
                points: vec![(0, 0), (9, 9)],
                curved: true,
            },
            Gesture::Type {
                text: "test".into(),
            },
        ] {
            let outcome = backend.begin(&gesture, 1, &|| false).map(|_| ());
            assert_eq!(outcome, Err(Error::Refused));
        }
        let observed = backend.begin(&Gesture::Observe, 1, &|| panic!("observation"));
        assert!(observed.unwrap().is_none());
    }

    #[test]
    fn a_button_without_a_title_is_known_by_its_description() {
        let labels = ["", "Bold", " "].map(String::from).to_vec();
        assert_eq!(named(Some(labels)), Labels::known(vec!["Bold".into()]));
        assert_eq!(named(Some(Vec::new())), Labels::known(Vec::new()));
    }

    // A busy application can hide a button that sends or deletes.
    #[test]
    fn an_application_that_did_not_answer_leaves_the_control_unknown() {
        assert_eq!(named(None), Labels::unanswered());
        assert!(!named(None).answered);
    }

    #[test]
    fn a_key_or_button_held_by_the_user_is_not_a_keyboard_failure() {
        let check = ToolError::AccessRefused("Mouse button is pressed.".into());
        let delivery = ToolError::Io {
            operation: "deliver",
            source: std::io::Error::other("test"),
        };
        for (gesture, error, held, reason) in [
            ("type", &check, true, Error::LocalInput),
            ("click", &check, true, Error::LocalInput),
            ("type", &check, false, Error::Keyboard),
            ("click", &check, false, Error::Input),
            // A key can still be down after a failed delivery. Say so.
            ("press", &delivery, true, Error::Keyboard),
            ("click", &delivery, true, Error::Input),
        ] {
            assert_eq!(stopped(gesture, error, held), reason, "{gesture} {held}");
        }
    }

    #[test]
    #[ignore = "reads one frame locally, no input"]
    fn local_display_geometry() {
        let backend = CuaForeground::new(Host::test()).unwrap();
        let image = backend
            .reader()
            .capture(foreground().unwrap_or_default())
            .expect("Screen Recording permission")
            .pixels;
        let screen = CGDisplayBounds(CGMainDisplayID());
        assert_eq!(
            image.dimensions(),
            (screen.size.width as u32, screen.size.height as u32)
        );
        assert!(image.pixels().any(|p| p.0 != [0; 3]));
    }
}
