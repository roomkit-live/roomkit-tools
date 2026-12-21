//! Supervised macOS desktop input using the embedded Cua Driver.

use crate::gestures::{Gesture, Navigation, desktop_shortcut};
use cua_driver_core::security_prompt::PromptInput::Refuse;
use platform_macos::{
    input::{
        GesturePhase, InteractiveInputBatch, InteractiveInputConfig,
        InteractiveInputEvent as Event, InteractiveInputSession as Session, PointerButton,
        PointerPhase, keyboard, mouse,
    },
    security_prompt,
};
use roomkit_tools_computer_use::{ForegroundInput, PointerHold};
use roomkit_tools_core::ToolError;

/// Driver identifier for host diagnostics.
pub const DRIVER: &str = "cua-driver-rs/0.82.0";

type Result<T> = std::result::Result<T, ToolError>;

fn refused() -> ToolError {
    ToolError::AccessRefused("Desktop target changed or input was refused".into())
}

// Never include text, key names or third-party error bodies in host logs.
fn failed<E>(_: E) -> ToolError {
    ToolError::Io {
        operation: "deliver desktop input through Cua",
        source: std::io::Error::other("Cua input failed"),
    }
}

fn session((w, h): (u32, u32)) -> Result<Session> {
    Session::open(InteractiveInputConfig::display(
        0.,
        0.,
        f64::from(w),
        f64::from(h),
    ))
    .map_err(failed)
}

fn send(session: &Session, sequence: u64, event: Event) -> Result<()> {
    session
        .dispatch(InteractiveInputBatch {
            first_sequence: sequence,
            events: vec![event],
        })
        .map_err(failed)?;
    Ok(())
}

// Bound each commit to one Cua Unicode event pair so focus can be checked
// again between chunks. UTF-8 byte count is an upper bound on UTF-16 units.
fn type_text(mut text: &str, mut commit: impl FnMut(u64, &str) -> Result<()>) -> Result<()> {
    let mut sequence = 1;
    while !text.is_empty() {
        let (chunk, rest) = text.split_at(text.floor_char_boundary(20));
        commit(sequence, chunk)?;
        sequence += 1;
        text = rest;
    }
    Ok(())
}

type Point = (u32, u32);

fn pointer(phase: PointerPhase, (x, y): Point, size: Point) -> Event {
    Event::Pointer {
        phase,
        button: Some(PointerButton::Left),
        x_normalized: f64::from(x) / f64::from(size.0),
        y_normalized: f64::from(y) / f64::from(size.1),
        modifiers: Vec::new(),
    }
}

fn scroll((x, y): Point, size: Point, dx: i32, dy: i32, precise: bool) -> Event {
    Event::Scroll {
        x_normalized: f64::from(x) / f64::from(size.0),
        y_normalized: f64::from(y) / f64::from(size.1),
        delta_x: -f64::from(dx),
        delta_y: -f64::from(dy),
        phase: GesturePhase::None,
        momentum_phase: GesturePhase::None,
        precise,
    }
}

fn check_point((x, y): Point) -> Result<()> {
    security_prompt::refuse_point(Refuse, f64::from(x), f64::from(y)).map_err(|_| refused())
}

/// Deliver one host-authorized gesture to the visible foreground desktop.
/// The host must resolve the exact target again in `still_target`, including
/// panels outside the active app. Poll a returned hold until released or
/// drop it to cancel. Observation never sends input.
///
/// # Errors
/// Rejects invalid gestures, changed focus, local interference, protected
/// prompts and driver failures. Delivery may be partial. Never replay on error.
pub fn begin(
    gesture: &Gesture,
    pid: i32,
    still_target: impl Fn() -> bool,
) -> Result<Option<PointerHold>> {
    if matches!(gesture, Gesture::Observe) {
        return Ok(None);
    }
    let check = |point| {
        if pid <= 0 || !still_target() {
            return Err(refused());
        }
        ForegroundInput::check_ready(pid, point)
    };
    let size = check(None)?;
    gesture.validate(size)?;
    let verify = |point| {
        if check(point)? != size {
            return Err(refused());
        }
        Ok(())
    };

    let point = gesture.point();
    if let Some((x, y)) = point
        && gesture.drop_point().is_none()
    {
        mouse::move_cursor_desktop(f64::from(x), f64::from(y)).map_err(failed)?;
        verify(point)?;
    }

    let click = |x: u32, y: u32, count, button: &str| {
        mouse::click_at_xy_desktop(Refuse, x.into(), y.into(), count, button).map_err(failed)
    };
    let wheel = |at: Point, dx, dy, precise| {
        let session = session(size)?;
        check_point(at)?;
        verify(Some(at))?;
        send(&session, 1, scroll(at, size, dx, dy, precise))
    };

    match gesture {
        Gesture::Observe | Gesture::Move { .. } => {}
        Gesture::Press { key } => {
            let (modifiers, key) = desktop_shortcut(key)?;
            let modifiers = modifiers.iter().map(String::as_str).collect::<Vec<_>>();
            keyboard::press_key_global(Refuse, &key, &modifiers).map_err(failed)?;
        }
        Gesture::Browser(Navigation::Back) => {
            verify(None)?;
            if !ForegroundInput::focused_browser(pid) {
                return Err(refused());
            }
            keyboard::press_key_global(Refuse, "[", &["cmd"]).map_err(failed)?;
        }
        Gesture::Browser(request) => {
            // Validated URL opens use the system handler, never synthesized typing.
            request.input().send(pid, still_target)?;
        }
        Gesture::Type { text } => {
            let session = session(size)?;
            type_text(text, |sequence, chunk| {
                security_prompt::refuse_frontmost_keys(Refuse).map_err(|_| refused())?;
                verify(None)?;
                send(
                    &session,
                    sequence,
                    Event::TextCommit {
                        text: chunk.to_owned(),
                    },
                )
            })?;
        }
        Gesture::Click { x, y } => {
            // The cursor is already at the destination. This API lets the
            // host veto the press after Cua's final hover settles.
            mouse::click_at_xy_desktop_preserving_cursor(
                Refuse,
                f64::from(*x),
                f64::from(*y),
                &|| {
                    verify(point)?;
                    Ok(())
                },
            )
            .map_err(failed)?;
        }
        Gesture::DoubleClick { x, y } => click(*x, *y, 2, "left")?,
        Gesture::TripleClick { x, y } => click(*x, *y, 3, "left")?,
        Gesture::RightClick { x, y } => click(*x, *y, 1, "right")?,
        Gesture::Drag { x, y, to_x, to_y } => {
            let (from, to) = ((*x, *y), (*to_x, *to_y));
            let session = session(size)?;
            check_point(from)?;
            check_point(to)?;
            verify(Some(from))?;
            if ForegroundInput::pointer_position() != Some(from) {
                return Err(refused());
            }
            let sequence = std::cell::Cell::new(0);
            let emit = |phase, at| {
                sequence.set(sequence.get() + 1);
                send(&session, sequence.get(), pointer(phase, at, size))
            };
            emit(PointerPhase::Down, from)?;
            PointerHold::finish_drag(
                from,
                to,
                pid,
                || still_target().then_some(()).ok_or_else(refused),
                |at| {
                    check_point(at)?;
                    emit(PointerPhase::Move, at)
                },
                |at| emit(PointerPhase::Up, at),
            )?;
        }
        Gesture::LongPress { x, y } => {
            let at = (*x, *y);
            let session = session(size)?;
            check_point(at)?;
            verify(point)?;
            let up = pointer(PointerPhase::Up, at, size);
            send(&session, 1, pointer(PointerPhase::Down, at, size))?;
            return Ok(Some(PointerHold::from_release(at, pid, move || {
                send(&session, 2, up)
            })));
        }
        Gesture::Scroll { x, y, lines } => wheel((*x, *y), 0, *lines, false)?,
        Gesture::ScrollPixels { x, y, dx, dy } => wheel((*x, *y), *dx, *dy, true)?,
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoked_target_stops_every_input_before_native_dispatch() {
        for action in [
            Gesture::Click { x: 0, y: 0 },
            Gesture::RightClick { x: 0, y: 0 },
            Gesture::DoubleClick { x: 0, y: 0 },
            Gesture::LongPress { x: 0, y: 0 },
            Gesture::TripleClick { x: 0, y: 0 },
            Gesture::Drag {
                x: 0,
                y: 0,
                to_x: 12,
                to_y: 23,
            },
            Gesture::ScrollPixels {
                x: 0,
                y: 0,
                dx: 10,
                dy: 12,
            },
            Gesture::Browser(Navigation::Visit("https://example.org".into())),
            Gesture::Browser(Navigation::Search {
                endpoint: "https://example.org/",
                query: "x".into(),
            }),
            Gesture::Browser(Navigation::Back),
            Gesture::Scroll {
                x: 0,
                y: 0,
                lines: 1,
            },
            Gesture::Move { x: 0, y: 0 },
            Gesture::Press {
                key: "return".into(),
            },
            Gesture::Type {
                text: "test".into(),
            },
        ] {
            assert!(begin(&action, 1, || false).is_err());
            assert!(begin(&action, -1, || panic!("invalid foreground")).is_err());
        }
        assert!(
            begin(&Gesture::Observe, -1, || panic!("observation"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn pixel_and_line_scroll_keep_coordinate_units_and_direction() {
        for (dx, dy, pixels) in [(80, -24, true), (0, 10, false)] {
            let Event::Scroll {
                x_normalized,
                y_normalized,
                delta_x,
                delta_y,
                precise,
                ..
            } = scroll((100, 50), (200, 200), dx, dy, pixels)
            else {
                panic!()
            };
            assert_eq!((x_normalized, y_normalized), (0.5, 0.25));
            assert_eq!((delta_x, delta_y), (-f64::from(dx), -f64::from(dy)));
            assert_eq!(precise, pixels);
        }
    }

    #[test]
    fn extended_shortcuts_are_canonical_and_driver_supported() {
        for (raw, expected) in [
            ("Control+Space", "ctrl+space"),
            ("Enter", "return"),
            ("Ctrl+Shift+ArrowLeft", "ctrl+shift+left"),
            ("F12", "f12"),
            ("forwarddelete", "forwarddelete"),
        ] {
            assert_eq!(Gesture::shortcut(raw).unwrap(), expected);
        }
        for raw in ["ctrl+ctrl+space", "f20", "cmd++"] {
            assert!(Gesture::shortcut(raw).is_err());
        }
    }

    #[test]
    fn text_commits_keep_unicode_intact_and_stop_on_revocation() {
        let text = "1234567890123456789🌵".repeat(3);
        let mut result = String::new();
        type_text(&text, |_, chunk| {
            assert!((1..=20).contains(&chunk.encode_utf16().count()));
            result.push_str(chunk);
            Ok(())
        })
        .unwrap();
        assert_eq!(text, result);
        let mut calls = vec![];
        assert!(
            type_text(&text, |sequence, _| {
                calls.push(sequence);
                if sequence == 2 {
                    return Err(refused());
                }
                Ok(())
            })
            .is_err()
        );
        assert_eq!(calls, [1, 2]);
    }
}
