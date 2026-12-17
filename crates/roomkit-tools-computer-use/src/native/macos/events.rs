//! Process-directed Quartz events. Never inject into the global event stream.
use super::{Result, Window, check, started};
use crate::{ComputerAction, native::Snapshot};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{
    CGEvent as Event, CGEventField as Field, CGEventFlags as Flags, CGEventSource as Source,
    CGEventSourceStateID as State, CGEventType as Kind, CGMouseButton, CGPreflightPostEventAccess,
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
    if Source::key_state(State::HIDSystemState, 53)
        || Source::button_state(State::HIDSystemState, CGMouseButton::Left)
        || Source::flags_state(State::HIDSystemState).intersects(
            Flags::MaskControl | Flags::MaskAlternate | Flags::MaskCommand | Flags::MaskShift,
        )
    {
        return Err(ToolError::AccessRefused(
            "Local input is active. Release keys and mouse buttons before retrying.".into(),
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
                "Unsupported key. Use an ANSI letter, digit, base key or navigation key.".into(),
            ));
        }
    })
}

pub(super) fn key(
    window: &Window,
    key: &str,
    modifiers: &[String],
    cancel: &CancellationToken,
) -> Result<&'static str> {
    let code = key_code(key)?;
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
    let event = |down| {
        let event = Event::new_keyboard_event(None, code, down).ok_or_else(unavailable)?;
        if !units.is_empty() {
            // SAFETY: Quartz copies this many UTF-16 code units from the live slice.
            unsafe {
                Event::keyboard_set_unicode_string(Some(&event), units.len() as _, units.as_ptr());
            }
        }
        Event::set_flags(Some(&event), flags);
        Ok::<_, ToolError>(event)
    };
    let up = event(false)?;
    let down = event(true)?;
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
    use super::{chunk, key_code};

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
        ] {
            assert_eq!(key_code(name).unwrap(), code);
        }
        for key in ["_", "+", "cmd+q", "é"] {
            assert!(key_code(key).is_err());
        }
    }
}
