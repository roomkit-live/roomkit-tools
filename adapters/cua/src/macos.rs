//! Supervised macOS desktop input using the embedded Cua Driver.

use crate::{
    gestures::{Gesture, parse_shortcut},
    stroke::{Place, Stroke},
};
use cua_driver_core::security_prompt::PromptInput::Refuse;
use objc2_core_graphics::{
    CGEvent, CGEventFlags as Flags, CGEventSource as Source, CGEventSourceStateID as State,
    CGMouseButton,
};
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
use std::time::{Duration, Instant};

/// Driver identifier for host diagnostics.
pub const DRIVER: &str = "cua-driver-rs/0.87.0";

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

// Checks the host's target, then the foreground and local input.
fn ready(
    pid: i32,
    point: Option<(u32, u32)>,
    still_target: impl Fn() -> bool,
) -> Result<(u32, u32)> {
    if pid <= 0 || !still_target() {
        return Err(refused());
    }
    ForegroundInput::check_ready(pid, point)
}

fn type_text(mut text: &str, mut commit: impl FnMut(&str) -> Result<()>) -> Result<()> {
    while !text.is_empty() {
        let (chunk, rest) = text.split_at(text.floor_char_boundary(TextInput::MAX_CHUNK));
        commit(chunk)?;
        text = rest;
    }
    Ok(())
}

/// A text that the host commits in chunks, so it can stop between two of them.
/// Every key is up between two commits. Dropping it types nothing more.
pub struct TextInput {
    session: Session,
    size: (u32, u32),
    pid: i32,
    sequence: u64,
}

impl TextInput {
    /// Longest chunk, in UTF-8 bytes. It bounds each commit to one Cua Unicode
    /// event pair, since a byte count is an upper bound on UTF-16 units.
    pub const MAX_CHUNK: usize = 20;

    /// Check the whole text and its target. Nothing is typed yet.
    ///
    /// # Errors
    /// Rejects an invalid text, a changed target and local input.
    pub fn open(text: &str, pid: i32, still_target: impl Fn() -> bool) -> Result<Self> {
        let size = ready(pid, None, still_target)?;
        let text = text.to_owned();
        Gesture::Type { text }.validate(size)?;
        Ok(Self {
            session: session(size)?,
            size,
            pid,
            sequence: 1,
        })
    }

    /// Type the next chunk of the text given to [`Self::open`].
    ///
    /// # Errors
    /// Rejects a chunk over [`Self::MAX_CHUNK`], a protected prompt, a changed
    /// target and local input. What was already typed stays.
    pub fn commit(&mut self, chunk: &str, still_target: impl Fn() -> bool) -> Result<()> {
        if chunk.is_empty() || chunk.len() > Self::MAX_CHUNK {
            return Err(refused());
        }
        security_prompt::refuse_frontmost_keys(Refuse).map_err(|_| refused())?;
        if ready(self.pid, None, still_target)? != self.size {
            return Err(refused());
        }
        let text = chunk.to_owned();
        send(&self.session, self.sequence, Event::TextCommit { text })?;
        self.sequence += 1;
        Ok(())
    }
}

impl std::fmt::Debug for TextInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextInput").finish_non_exhaustive()
    }
}

// Whether the user holds a key that changes or cancels a press, or another
// button. The left one is down because of the stroke itself.
fn local_input() -> bool {
    let state = State::HIDSystemState;
    let modifiers =
        Flags::MaskControl | Flags::MaskAlternate | Flags::MaskCommand | Flags::MaskShift;
    Source::key_state(state, ESCAPE)
        || Source::flags_state(state).intersects(modifiers)
        || [CGMouseButton::Right, CGMouseButton::Center]
            .into_iter()
            .any(|button| Source::button_state(state, button))
}

fn pointer() -> Option<Place> {
    let at = CGEvent::location(Some(&*CGEvent::new(None)?));
    Some((at.x, at.y))
}

/// What to do with the pointer after the last place it was sent to.
#[derive(Debug, PartialEq, Eq)]
enum Arrival {
    There,
    /// macOS has not handled the last event yet.
    Late,
    /// The user moved it.
    Elsewhere,
}

fn arrival(at: Place, previous: Place, last: Place, waited: Duration) -> Arrival {
    let near = |to: Place| (at.0 - to.0).hypot(at.1 - to.1) <= 2.;
    if near(last) {
        Arrival::There
    } else if near(previous) && waited < Drawing::PATIENCE {
        Arrival::Late
    } else {
        Arrival::Elsewhere
    }
}

const ESCAPE: u16 = 53;

/// One stroke of a drawing, in short steps, so that the host can stop between
/// two of them. The primary button is down from [`Self::begin`] to the end of
/// the stroke. Dropping it releases the button where the pointer was sent last.
pub struct Drawing {
    session: Session,
    size: (u32, u32),
    pid: i32,
    sequence: u64,
    stroke: Stroke,
    previous: Place,
    last: Place,
    sent: Instant,
    pressed: bool,
}

impl Drawing {
    const PATIENCE: Duration = Duration::from_millis(150);

    /// Move the pointer to the first point and press the button there.
    ///
    /// # Errors
    /// Rejects any gesture but [`Gesture::Draw`], a point outside the display,
    /// a changed target, a protected prompt and local input.
    pub fn begin(gesture: &Gesture, pid: i32, still_target: impl Fn() -> bool) -> Result<Self> {
        let Gesture::Draw { points, curved } = gesture else {
            return Err(refused());
        };
        let size = ready(pid, None, &still_target)?;
        gesture.validate(size)?;
        let start = gesture.point().ok_or_else(refused)?;
        let (x, y) = (f64::from(start.0), f64::from(start.1));
        mouse::move_cursor_desktop(x, y).map_err(failed)?;
        security_prompt::refuse_point(Refuse, x, y).map_err(|_| refused())?;
        let session = session(size)?;
        if ready(pid, Some(start), &still_target)? != size {
            return Err(refused());
        }
        let stroke = Stroke::new(points, *curved, size).ok_or_else(refused)?;
        // A press that failed can still have happened. Dropping the drawing
        // releases it.
        let mut drawing = Self {
            session,
            size,
            pid,
            sequence: 1,
            stroke,
            previous: (x, y),
            last: (x, y),
            sent: Instant::now(),
            pressed: true,
        };
        drawing.send(PointerPhase::Down)?;
        Ok(drawing)
    }

    /// Draw the next short part. True once the button is released at the last
    /// point.
    ///
    /// # Errors
    /// Releases the button and stops on Escape, a modifier, another button, a
    /// pointer moved by hand, a changed target or foreground. What was already
    /// drawn stays.
    pub fn poll(&mut self, still_target: impl Fn() -> bool) -> Result<bool> {
        if !self.pressed {
            return Ok(true);
        }
        let current =
            !local_input() && ForegroundInput::foreground_pid() == Some(self.pid) && still_target();
        let at = pointer().filter(|_| current);
        let arrival = at.map_or(Arrival::Elsewhere, |at| {
            arrival(at, self.previous, self.last, self.sent.elapsed())
        });
        match arrival {
            Arrival::There => {}
            Arrival::Late => return Ok(false),
            Arrival::Elsewhere => {
                self.release()?;
                return Err(refused());
            }
        }
        let Some(place) = self.stroke.advance() else {
            self.release()?;
            return Ok(true);
        };
        self.previous = std::mem::replace(&mut self.last, place);
        self.send(PointerPhase::Move)?;
        Ok(false)
    }

    // The button in every event makes a move a drag.
    fn send(&mut self, phase: PointerPhase) -> Result<()> {
        let (width, height) = (f64::from(self.size.0), f64::from(self.size.1));
        let event = Event::Pointer {
            phase,
            button: Some(PointerButton::Left),
            x_normalized: self.last.0 / width,
            y_normalized: self.last.1 / height,
            modifiers: Vec::new(),
        };
        let sequence = self.sequence;
        self.sequence += 1;
        self.sent = Instant::now();
        send(&self.session, sequence, event)
    }

    fn release(&mut self) -> Result<()> {
        self.pressed = false;
        self.send(PointerPhase::Up)
    }
}

impl Drop for Drawing {
    fn drop(&mut self) {
        if self.pressed {
            drop(self.release());
        }
    }
}

impl std::fmt::Debug for Drawing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Drawing").finish_non_exhaustive()
    }
}

/// Deliver one host-authorized gesture to the visible foreground desktop.
/// The host must resolve the exact target again in `still_target`, including
/// panels outside the active app. Poll a returned hold until released or
/// drop it to cancel. A text or a stroke is complete when this returns: use
/// [`TextInput`] or [`Drawing`] to stop in the middle. Observation never sends
/// input.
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
    if matches!(gesture, Gesture::Fill { .. }) {
        return Err(refused());
    }
    if let Gesture::Type { text } = gesture {
        let mut input = TextInput::open(text, pid, &still_target)?;
        type_text(text, |chunk| input.commit(chunk, &still_target))?;
        return Ok(None);
    }
    if matches!(gesture, Gesture::Draw { .. }) {
        let mut drawing = Drawing::begin(gesture, pid, &still_target)?;
        while !drawing.poll(&still_target)? {
            std::thread::sleep(Duration::from_millis(8));
        }
        return Ok(None);
    }
    let check = |point| ready(pid, point, &still_target);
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
        Gesture::Observe
        | Gesture::Type { .. }
        | Gesture::Fill { .. }
        | Gesture::Draw { .. }
        | Gesture::Move { .. } => {}
        Gesture::Press { key } => {
            let (modifiers, key) = parse_shortcut(key)?;
            let modifiers = modifiers.iter().map(String::as_str).collect::<Vec<_>>();
            keyboard::press_key_global(Refuse, &key, &modifiers).map_err(failed)?;
        }
        Gesture::Click { x, y } => {
            // The cursor is already at the destination. This API lets the
            // host veto the press after Cua's final hover settles.
            mouse::click_desktop(
                Refuse,
                (f64::from(*x), f64::from(*y)),
                PointerButton::Left,
                1,
                &[],
                true,
                &|| {
                    verify(point)?;
                    Ok(())
                },
            )
            .map_err(failed)?;
        }
        Gesture::DoubleClick { x, y } | Gesture::RightClick { x, y } => {
            let (count, button) = if matches!(gesture, Gesture::RightClick { .. }) {
                (1, PointerButton::Right)
            } else {
                (2, PointerButton::Left)
            };
            let at = (f64::from(*x), f64::from(*y));
            mouse::click_desktop(Refuse, at, button, count, &[], false, &|| Ok(()))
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
            Gesture::Draw {
                points: vec![(0, 0), (9, 9)],
                curved: false,
            },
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
        type_text(&text, |chunk| {
            assert!((1..=20).contains(&chunk.encode_utf16().count()));
            result.push_str(chunk);
            Ok(())
        })
        .unwrap();
        assert_eq!(text, result);
        let mut calls = 0;
        assert!(
            type_text(&text, |_| {
                calls += 1;
                if calls == 2 {
                    return Err(refused());
                }
                Ok(())
            })
            .is_err()
        );
        assert_eq!(calls, 2);
        assert!(TextInput::open("test", 1, || false).is_err());
        assert!(TextInput::open("test", -1, || panic!("invalid foreground")).is_err());
    }

    #[test]
    fn a_stroke_waits_for_macos_and_yields_to_the_hand_of_the_user() {
        let (previous, last) = ((100., 100.), (108., 100.));
        let after = |at, millis| arrival(at, previous, last, Duration::from_millis(millis));
        assert_eq!(after((107.5, 100.), 8), Arrival::There);
        assert_eq!(after((100., 100.4), 8), Arrival::Late);
        assert_eq!(after((100., 100.), 150), Arrival::Elsewhere);
        assert_eq!(after((108., 104.), 8), Arrival::Elsewhere);
    }

    #[test]
    fn only_a_stroke_can_be_drawn() {
        let click = Gesture::Click { x: 1, y: 1 };
        assert!(Drawing::begin(&click, 1, || panic!("not a stroke")).is_err());
    }

    // Hosts log this identifier, so it must name the driver that is linked.
    #[test]
    fn the_driver_identifier_follows_the_pinned_release() {
        let version = DRIVER.strip_prefix("cua-driver-rs/").unwrap();
        let manifest = include_str!("../Cargo.toml");
        let pinned = manifest
            .matches(&format!("version = \"={version}\""))
            .count();
        assert_eq!(pinned, 2, "{DRIVER} is not the pinned driver");
        assert!(manifest.contains(&format!("cua-driver-rs-v{version}")));
    }
}
