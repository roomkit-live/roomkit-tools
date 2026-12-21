//! Supervised macOS desktop input using the embedded Cua Driver.

use crate::gestures::{Gesture, parse_shortcut};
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
    if let Some((x, y)) = point {
        mouse::move_cursor_desktop(f64::from(x), f64::from(y)).map_err(failed)?;
        verify(point)?;
    }

    match gesture {
        Gesture::Observe | Gesture::Move { .. } => {}
        Gesture::Press { key } => {
            let (modifiers, key) = parse_shortcut(key)?;
            let modifiers = modifiers.iter().map(String::as_str).collect::<Vec<_>>();
            keyboard::press_key_global(Refuse, &key, &modifiers).map_err(failed)?;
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
        Gesture::DoubleClick { x, y } | Gesture::RightClick { x, y } => {
            let (count, button) = if matches!(gesture, Gesture::RightClick { .. }) {
                (1, "right")
            } else {
                (2, "left")
            };
            mouse::click_at_xy_desktop(Refuse, f64::from(*x), f64::from(*y), count, button)
                .map_err(failed)?;
        }
        Gesture::LongPress { x, y } | Gesture::Scroll { x, y, .. } => {
            let session = session(size)?;
            let (px, py) = (f64::from(*x), f64::from(*y));
            let x_normalized = px / f64::from(size.0);
            let y_normalized = py / f64::from(size.1);
            security_prompt::refuse_point(Refuse, px, py).map_err(|_| refused())?;
            verify(point)?;
            if let Gesture::Scroll { lines, .. } = gesture {
                send(
                    &session,
                    1,
                    Event::Scroll {
                        x_normalized,
                        y_normalized,
                        delta_x: 0.,
                        delta_y: -f64::from(*lines),
                        phase: GesturePhase::None,
                        momentum_phase: GesturePhase::None,
                        precise: false,
                    },
                )?;
            } else {
                let button = |phase| Event::Pointer {
                    phase,
                    button: Some(PointerButton::Left),
                    x_normalized,
                    y_normalized,
                    modifiers: Vec::new(),
                };
                let up = button(PointerPhase::Up);
                send(&session, 1, button(PointerPhase::Down))?;
                return Ok(Some(PointerHold::from_release((*x, *y), pid, move || {
                    send(&session, 2, up)
                })));
            }
        }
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
