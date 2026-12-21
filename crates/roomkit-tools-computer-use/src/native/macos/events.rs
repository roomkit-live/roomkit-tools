//! Quartz event construction. Window tools are always process-directed.
//! Only the explicit foreground host uses the desktop keyboard stream.
use super::{Result, Window, check, started};
use crate::{ComputerAction, native::Snapshot};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{
    CGEvent as Event, CGEventField as Field, CGEventFlags as Flags, CGEventSource as Source,
    CGEventSourceStateID as State, CGEventTapLocation, CGEventType as Kind, CGMouseButton,
    CGPreflightPostEventAccess,
};
use roomkit_tools_core::ToolError;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

type Owned = CFRetained<Event>;

fn unavailable() -> ToolError {
    ToolError::UnsupportedResource("Could not create a native input event.".into())
}

pub(super) fn ready() -> Result<()> {
    if !CGPreflightPostEventAccess() {
        return Err(ToolError::AccessRefused(
            "macOS denied event posting. Check Accessibility permissions.".into(),
        ));
    }
    modifiers_idle()?;
    if Source::button_state(State::HIDSystemState, CGMouseButton::Left) {
        return Err(ToolError::AccessRefused("Mouse button is pressed.".into()));
    }
    Ok(())
}

pub(super) fn modifiers_idle() -> Result<()> {
    if Source::key_state(State::HIDSystemState, 53) {
        return Err(ToolError::AccessRefused("Escape is pressed.".into()));
    }
    if Source::flags_state(State::HIDSystemState).intersects(
        Flags::MaskControl | Flags::MaskAlternate | Flags::MaskCommand | Flags::MaskShift,
    ) {
        return Err(ToolError::AccessRefused(
            "Keyboard modifier is active.".into(),
        ));
    }
    Ok(())
}

// Allocate the matching up event first. Every path out of a drag (including
// cancellation) releases at the start point unless the end was verified.
struct Release<'a> {
    window: &'a Window,
    up: Owned,
    drag: Option<(&'a Snapshot, CGPoint)>,
}

impl Drop for Release<'_> {
    fn drop(&mut self) {
        let target = self.window.target;
        if started(target.pid) == Some(target.started) {
            Event::post_to_pid(target.pid, Some(&self.up));
            if let Some((snapshot, p)) = self.drag {
                snapshot.emit("release", Some([p.x, p.y]));
            }
        }
    }
}

fn route(event: &Event, window: &Window) {
    for field in [
        Field::MouseEventWindowUnderMousePointer,
        Field::MouseEventWindowUnderMousePointerThatCanHandleThisEvent,
    ] {
        Event::set_integer_value_field(Some(event), field, i64::from(window.target.number));
    }
    Event::set_flags(Some(event), Flags::empty());
}

// PID delivery skips the WindowServer conversion from screen to window
// coordinates. This symbol is not part of the public SDK. Resolve it at
// runtime and fail closed rather than posting a global or misdirected event.
fn position(event: &Event, window: &Window, point: CGPoint) -> Result<()> {
    let local = CGPoint::new(point.x - window.frame[0], point.y - window.frame[1]);
    Event::set_location(Some(event), point);
    // SAFETY: we pass a live CGEvent and a CGPoint by value to the matching
    // CoreGraphics function. No function pointer is retained across calls.
    unsafe {
        let symbol = libc::dlsym(libc::RTLD_DEFAULT, c"CGEventSetWindowLocation".as_ptr());
        if symbol.is_null() {
            return Err(ToolError::UnsupportedResource(
                "Targeted pointer input is unavailable on this macOS version.".into(),
            ));
        }
        let set =
            std::mem::transmute::<*mut libc::c_void, unsafe extern "C" fn(&Event, CGPoint)>(symbol);
        set(event, local);
    }
    Ok(())
}

fn mouse(window: &Window, kind: Kind, point: CGPoint) -> Result<Owned> {
    // post_to_pid skips WindowServer hit testing. The two mouse fields
    // alone leave AppKit's windowNumber at zero, so start with a targeted
    // NSEvent and then supply global top-left coordinates to Quartz.
    let kind = match kind {
        Kind::LeftMouseUp => NSEventType::LeftMouseUp,
        Kind::LeftMouseDragged => NSEventType::LeftMouseDragged,
        Kind::LeftMouseDown => NSEventType::LeftMouseDown,
        _ => return Err(unavailable()),
    };
    let event = objc2::exception::catch(|| {
        objc2::rc::autoreleasepool(|_| {
            let clock = Event::new(None)?;
            let time = Duration::from_nanos(Event::timestamp(Some(&clock))).as_secs_f64();
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind, point, NSEventModifierFlags::empty(), time,
                isize::try_from(window.target.number).ok()?, None, 1, 1, 1.0,
            )?;
            Event::new_copy(Some(&*event.CGEvent()?))
        })
    }).map_err(|_| unavailable())?.ok_or_else(unavailable)?;
    position(&event, window, point)?;
    route(&event, window);
    Event::set_integer_value_field(Some(&event), Field::MouseEventClickState, 1);
    Ok(event)
}

pub(super) fn pointer(
    snapshot: &Snapshot,
    action: &ComputerAction,
    verify: impl Fn() -> Result<()>,
) -> Result<&'static str> {
    let window = &snapshot.window;
    let point = |x, y| {
        let [x, y] = snapshot.point(x, y)?;
        Ok::<_, ToolError>(CGPoint::new(x, y))
    };
    ready()?;
    let pid = window.target.pid;
    let (origin, end) = match *action {
        ComputerAction::Click { x, y } => (point(x, y)?, None),
        ComputerAction::Drag {
            from_x,
            from_y,
            to_x,
            to_y,
        } => (point(from_x, from_y)?, Some(point(to_x, to_y)?)),
        ComputerAction::Scroll {
            x,
            y,
            delta_x,
            delta_y,
        } => {
            let at = point(x, y)?;
            let event = mouse(window, Kind::LeftMouseDown, at)?;
            Event::set_type(Some(&event), Kind::ScrollWheel);
            Event::set_integer_value_field(
                Some(&event),
                Field::ScrollWheelEventDeltaAxis1,
                i64::from(delta_y),
            );
            Event::set_integer_value_field(
                Some(&event),
                Field::ScrollWheelEventDeltaAxis2,
                i64::from(delta_x),
            );
            verify()?;
            snapshot.emit("target", Some([at.x, at.y]));
            Event::post_to_pid(pid, Some(&event));
            return Ok("Sent scroll input. Verify the result.");
        }
        ComputerAction::TypeText { .. }
        | ComputerAction::ClickElement { .. }
        | ComputerAction::PressKey { .. }
        | ComputerAction::FocusWindow {}
        | ComputerAction::SetWindowFrame { .. } => return Err(unavailable()),
    };
    let up = mouse(window, Kind::LeftMouseUp, origin)?;
    let down = mouse(window, Kind::LeftMouseDown, origin)?;
    verify()?;
    snapshot.emit("target", Some([origin.x, origin.y]));
    Event::post_to_pid(pid, Some(&down));
    let mut release = Release {
        window,
        up,
        drag: end.map(|_| (snapshot, origin)),
    };
    if let Some(end) = end {
        for step in 1..=12 {
            std::thread::sleep(Duration::from_millis(10));
            let t = f64::from(step) / 12.0;
            let p = CGPoint::new(
                origin.x + (end.x - origin.x) * t,
                origin.y + (end.y - origin.y) * t,
            );
            let event = mouse(window, Kind::LeftMouseDragged, p)?;
            ready()?;
            verify()?;
            Event::post_to_pid(pid, Some(&event));
            snapshot.emit("move", Some([p.x, p.y]));
        }
        verify()?;
        position(&release.up, window, end)?;
        release.drag = Some((snapshot, end));
    }
    drop(release);
    Ok("Sent pointer input. Verify the result.")
}

// ANSI physical positions for shortcuts. Literal text has a separate delivery path.
fn key_code(name: &str) -> Result<u16> {
    let lower = name.to_ascii_lowercase();
    if lower.len() == 1 {
        let positions = "asdfhgzxcv_bqweryt123465=97-80]ou[ip_lj'k;\\,/nm.\t `";
        if lower != "_"
            && let Some(index) = positions.find(&lower)
        {
            return u16::try_from(index).map_err(|_| unavailable());
        }
    }
    Ok(match lower.as_str() {
        "enter" | "return" => 36,
        "tab" => 48,
        "space" => 49,
        "backspace" | "delete" => 51,
        "escape" | "esc" => 53,
        // HIToolbox Events.h, kVK_F1 through kVK_F20.
        "f1" => 122,
        "f2" => 120,
        "f3" => 99,
        "f4" => 118,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f8" => 100,
        "f9" => 101,
        "f10" => 109,
        "f11" => 103,
        "f12" => 111,
        "f13" => 105,
        "f14" => 107,
        "f15" => 113,
        "f16" => 106,
        "f17" => 64,
        "f18" => 79,
        "f19" => 80,
        "f20" => 90,
        "home" => 115,
        "pageup" => 116,
        "forwarddelete" => 117,
        "end" => 119,
        "pagedown" => 121,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        _ => {
            return Err(ToolError::InvalidInput(
                "Unsupported key. Use an ANSI letter, digit, base key, navigation key or F1-F20."
                    .into(),
            ));
        }
    })
}

pub(super) fn parse_shortcut(shortcut: &str) -> Result<(Vec<String>, String)> {
    let lower = shortcut.to_ascii_lowercase();
    let mut parts = lower.split('+');
    let key = match parts.next_back().unwrap_or_default() {
        "enter" => "return",
        "delete" => "backspace",
        "esc" => "escape",
        "arrowleft" => "left",
        "arrowright" => "right",
        "arrowup" => "up",
        "arrowdown" => "down",
        " " => "space",
        key => key,
    };
    if key.chars().any(char::is_control) {
        return Err(ToolError::InvalidInput("Invalid shortcut key.".into()));
    }
    key_code(key)?;
    let mut modifiers = Vec::new();
    for part in parts {
        let modifier = match part {
            "cmd" | "command" | "meta" | "super" => "cmd",
            "ctrl" | "control" => "ctrl",
            "option" | "alt" => "alt",
            "shift" => "shift",
            _ => return Err(ToolError::InvalidInput("Unknown modifier.".into())),
        };
        if modifiers.iter().any(|m| m == modifier) {
            return Err(ToolError::InvalidInput("Duplicate modifier.".into()));
        }
        modifiers.push(modifier.to_owned());
    }
    Ok((modifiers, key.to_owned()))
}

#[test]
fn shortcuts_are_normalized_before_review() {
    for (shortcut, modifiers, key) in [
        ("Control+Shift+ArrowLeft", vec!["ctrl", "shift"], "left"),
        ("Command+Space", vec!["cmd"], "space"),
        ("Option+F12", vec!["alt"], "f12"),
        ("Enter", vec![], "return"),
        ("Cmd+Delete", vec!["cmd"], "backspace"),
    ] {
        let (mods, main) = parse_shortcut(shortcut).unwrap();
        assert_eq!(mods, modifiers);
        assert_eq!(main, key);
    }
    for bad in [
        "Cmd+Meta+Q",
        "Shift",
        "F21",
        "Cmd+Q+X",
        "cmd+",
        "Tab+X",
        "\t",
    ] {
        assert!(parse_shortcut(bad).is_err());
    }
}

fn key_flags(modifiers: &[String]) -> Result<Flags> {
    let mut flags = Flags::empty();
    for modifier in modifiers {
        flags |= match modifier.as_str() {
            "ctrl" => Flags::MaskControl,
            "alt" | "option" => Flags::MaskAlternate,
            "cmd" | "meta" | "super" => Flags::MaskCommand,
            "shift" => Flags::MaskShift,
            _ => return Err(ToolError::InvalidInput("Unknown modifier.".into())),
        };
    }
    Ok(flags)
}

fn keyboard_event(
    source: Option<&Source>,
    code: u16,
    down: bool,
    flags: Flags,
    units: &[u16],
) -> Result<Owned> {
    let event = Event::new_keyboard_event(source, code, down).ok_or_else(unavailable)?;
    if !units.is_empty() {
        // SAFETY: Quartz copies this many UTF-16 code units from the live slice.
        unsafe {
            Event::keyboard_set_unicode_string(Some(&event), units.len() as _, units.as_ptr());
        }
    }
    Event::set_flags(Some(&event), flags);
    Ok(event)
}

pub(super) fn foreground(
    shortcut: Option<(&str, &[String])>,
    text: &str,
    verify: impl Fn() -> Result<()>,
) -> Result<()> {
    // Let WindowServer route both text and shortcuts to the active responder.
    // Sending to the workspace PID bypasses non-activating search panels.
    foreground_keys(
        shortcut,
        text,
        || {
            ready()?;
            verify()
        },
        |tap, event| Event::post(tap, Some(event)),
    )
}

fn foreground_keys(
    shortcut: Option<(&str, &[String])>,
    text: &str,
    verify: impl Fn() -> Result<()>,
    post: impl Fn(CGEventTapLocation, &Event),
) -> Result<()> {
    // Keep synthesized keyboard state separate from the hardware state
    // sampled by ready(). The session still routes input to the key window.
    let source = Source::new(State::Private).ok_or_else(unavailable)?;
    let send = |code, flags: Flags, units: &[u16]| {
        // Prepare every release before committing a chord. Nothing after
        // verification can fail or abort between a key down and its release.
        let modifiers = [
            (55, Flags::MaskCommand),
            (56, Flags::MaskShift),
            (58, Flags::MaskAlternate),
            (59, Flags::MaskControl),
        ];
        let mut events = Vec::with_capacity(2 + 2 * modifiers.len());
        let mut held = Flags::empty();
        for (key, flag) in modifiers {
            if flags.contains(flag) {
                held.insert(flag);
                events.push(keyboard_event(Some(&source), key, true, held, &[])?);
            }
        }
        events.push(keyboard_event(Some(&source), code, true, flags, units)?);
        events.push(keyboard_event(Some(&source), code, false, flags, units)?);
        for (key, flag) in modifiers.into_iter().rev() {
            if flags.contains(flag) {
                held.remove(flag);
                events.push(keyboard_event(Some(&source), key, false, held, &[])?);
            }
        }
        verify()?;
        for event in events {
            post(CGEventTapLocation::SessionEventTap, &event);
        }
        Ok::<_, ToolError>(())
    };
    if let Some((key, modifiers)) = shortcut {
        return send(key_code(key)?, key_flags(modifiers)?, &[]);
    }
    let units: Vec<_> = text.encode_utf16().collect();
    let mut rest = units.as_slice();
    while !rest.is_empty() {
        let (part, tail) = chunk(rest);
        send(0, Flags::empty(), part)?;
        rest = tail;
    }
    Ok(())
}

pub(super) fn key(
    window: &Window,
    key: &str,
    modifiers: &[String],
    cancel: &CancellationToken,
) -> Result<&'static str> {
    let code = key_code(key)?;
    let flags = key_flags(modifiers)?;
    keystroke(window, code, flags, &[], cancel)?;
    Ok("Sent key input. Verify the result.")
}

// Keep each Quartz event short and never split a UTF-16 surrogate pair.
fn chunk(units: &[u16]) -> (&[u16], &[u16]) {
    let limit = if matches!(units.get(15), Some(0xd800..=0xdbff)) {
        15
    } else {
        16
    };
    units.split_at(units.len().min(limit))
}

pub(super) fn text(
    window: &Window,
    text: &str,
    cancel: &CancellationToken,
    verify: impl Fn() -> Result<()>,
) -> Result<()> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut rest = units.as_slice();
    while !rest.is_empty() {
        let (part, tail) = chunk(rest);
        verify()?;
        keystroke(window, 0, Flags::empty(), part, cancel)?;
        rest = tail;
    }
    Ok(())
}

fn keystroke(
    window: &Window,
    code: u16,
    flags: Flags,
    units: &[u16],
    cancel: &CancellationToken,
) -> Result<()> {
    let up = keyboard_event(None, code, false, flags, units)?;
    let down = keyboard_event(None, code, true, flags, units)?;
    ready()?;
    check(cancel)?;
    Event::post_to_pid(window.target.pid, Some(&down));
    drop(Release {
        window,
        up,
        drag: None,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        CGEventTapLocation, Event, Field, Flags, Kind, chunk, foreground_keys, key_code,
        unavailable,
    };
    use std::cell::{Cell, RefCell};

    #[test]
    fn shortcut_releases_every_modifier_before_the_next_text() {
        let sequence = RefCell::new(Vec::new());
        let record = |_, event: &Event| {
            sequence.borrow_mut().push((
                Event::integer_value_field(Some(event), Field::KeyboardEventKeycode),
                Event::flags(Some(event)),
            ));
        };
        let cmd = Flags::MaskCommand;
        let shift = Flags::MaskShift;
        let none = Flags::empty();
        let modifiers = ["cmd".into(), "shift".into()];
        foreground_keys(Some(("t", &modifiers)), "", || Ok(()), record).unwrap();
        foreground_keys(None, "query", || Ok(()), record).unwrap();
        assert_eq!(
            sequence.into_inner(),
            [
                (55, cmd),
                (56, cmd | shift),
                (17, cmd | shift),
                (17, cmd | shift),
                (56, cmd),
                (55, none),
                (0, none),
                (0, none),
            ]
        );
    }

    #[test]
    fn a_cancelled_shortcut_posts_no_modifiers() {
        let modifiers = ["cmd".into()];
        assert!(
            foreground_keys(
                Some(("l", &modifiers)),
                "",
                || Err(unavailable()),
                |_, _| panic!("input after cancellation")
            )
            .is_err()
        );
    }

    #[test]
    fn foreground_text_and_return_follow_the_session_keyboard() {
        let events = RefCell::new(Vec::new());
        let record = |tap, event: &Event| {
            assert_eq!(tap, CGEventTapLocation::SessionEventTap);
            let mut units = [0u16; 16];
            let mut length = 0;
            // SAFETY: both outputs point to live storage of the specified size.
            unsafe {
                Event::keyboard_get_unicode_string(
                    Some(event),
                    16,
                    &raw mut length,
                    units.as_mut_ptr(),
                );
            }
            events.borrow_mut().push((
                Event::r#type(Some(event)),
                Event::integer_value_field(Some(event), Field::KeyboardEventKeycode),
                String::from_utf16(&units[..usize::try_from(length).unwrap()]).unwrap(),
            ));
        };
        foreground_keys(None, "Calculator", || Ok(()), record).unwrap();
        foreground_keys(Some(("return", &[])), "", || Ok(()), record).unwrap();
        let events = events.into_inner();
        assert_eq!(events.len(), 4);
        assert_eq!(events[0], (Kind::KeyDown, 0, "Calculator".into()));
        assert_eq!(events[1].0, Kind::KeyUp);
        assert_eq!((events[2].0, events[2].1), (Kind::KeyDown, 36));
        assert_eq!((events[3].0, events[3].1), (Kind::KeyUp, 36));
    }

    #[test]
    fn a_revoked_focus_stops_before_the_next_pair() {
        let delivered = Cell::new(0);
        let result = foreground_keys(
            None,
            "abcdefghijklmnopqrst",
            || {
                if delivered.get() == 0 {
                    Ok(())
                } else {
                    Err(unavailable())
                }
            },
            |_, _| delivered.set(delivered.get() + 1),
        );
        assert!(result.is_err());
        assert_eq!(delivered.get(), 2);
    }

    #[test]
    fn unicode_events_preserve_non_bmp_characters_at_the_boundary() {
        let text = "123456789012345🎵 café";
        let encoded: Vec<_> = text.encode_utf16().collect();
        let (first, rest) = chunk(&encoded);
        assert_eq!(String::from_utf16(first).unwrap(), "123456789012345");
        assert_eq!(String::from_utf16(rest).unwrap(), "🎵 café");
        assert_eq!(chunk(rest).0, rest);
    }

    #[test]
    fn shortcuts_use_ansi_positions_and_reject_chords_in_key() {
        for (name, code) in [
            ("A", 0),
            ("Y", 16),
            ("t", 17),
            ("6", 22),
            ("0", 29),
            ("Backspace", 51),
            ("Enter", 36),
            ("return", 36),
            ("left", 123),
            ("F1", 122),
            ("f12", 111),
            ("F20", 90),
        ] {
            assert_eq!(key_code(name).unwrap(), code);
        }
        for key in ["_", "+", "cmd+q", "é", "f0", "f21"] {
            assert!(key_code(key).is_err());
        }
    }
}
