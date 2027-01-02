//! Supervised foreground input through SendInput.
//!
//! Like the macOS driver, every gesture stops when local input is active:
//! a held modifier, Escape or mouse button, or a pointer moved by hand.
//! Windows silently drops input to an elevated window (UIPI), so this
//! refuses those windows instead of reporting a gesture that never arrived.
use super::{
    Shared,
    display::{self, Monitor},
    focus,
};
use crate::{
    Error, NextKey, Ongoing, Permit, Point, Result, Travel,
    gestures::{Gesture, parse_shortcut},
    typing::Typing,
};
use roomkit_tools_cua::stroke::Stroke;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, POINT},
    Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
        TOKEN_QUERY, TokenIntegrityLevel,
    },
    System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetKeyboardLayout, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE,
            KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
            KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN,
            MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL,
            MOUSEINPUT, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DOWN,
            VK_ESCAPE, VK_LBUTTON, VK_LEFT, VK_LWIN, VK_MBUTTON, VK_MENU, VK_RBUTTON, VK_RETURN,
            VK_RIGHT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP, VK_XBUTTON1, VK_XBUTTON2,
            VkKeyScanExW,
        },
        WindowsAndMessaging::{
            GetCursorPos, GetWindowThreadProcessId, SPI_GETWHEELSCROLLLINES,
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetCursorPos, SystemParametersInfoW, WHEEL_DELTA,
            WindowFromPoint,
        },
    },
};

const FAILED: Error = Error::Input;
const LOCAL: Error = Error::LocalInput;
const ELEVATED: Error = Error::Elevated;
const LAYOUT: Error = Error::ShortcutLayout;
const TRAVEL: Duration = Duration::from_millis(120);
const HOLD: Duration = Duration::from_millis(650);

pub(super) fn down(key: u16) -> bool {
    // SAFETY: GetAsyncKeyState accepts any virtual-key code.
    let state = unsafe { GetAsyncKeyState(i32::from(key)) };
    state < 0
}

fn modifiers_or_escape() -> bool {
    [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, VK_ESCAPE]
        .into_iter()
        .any(|k| down(k.0))
}

// The left button is tracked separately while a long press holds it.
fn other_buttons() -> bool {
    [VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
        .into_iter()
        .any(|k| down(k.0))
}

fn idle() -> Result<()> {
    if modifiers_or_escape() || other_buttons() || down(VK_LBUTTON.0) {
        return Err(LOCAL);
    }
    Ok(())
}

fn pointer() -> windows::core::Result<POINT> {
    let mut point = POINT::default();
    // SAFETY: the pointer refers to a local POINT during the call.
    unsafe { GetCursorPos(&raw mut point) }?;
    Ok(point)
}

fn near(a: POINT, b: POINT, tolerance: f64) -> bool {
    f64::from(a.x - b.x).hypot(f64::from(a.y - b.y)) <= tolerance
}

impl Shared {
    fn pointer(&self) -> Result<POINT> {
        pointer().map_err(|error| {
            self.host
                .failed("input · GetCursorPos", error.code(), FAILED)
        })
    }

    fn place(&self, point: POINT) -> Result<()> {
        // SAFETY: SetCursorPos takes physical coordinates by value.
        unsafe { SetCursorPos(point.x, point.y) }.map_err(|error| {
            self.host
                .failed("input · SetCursorPos", error.code(), FAILED)
        })
    }

    fn monitor(&self) -> Result<Monitor> {
        self.controlled()
            .ok_or_else(|| self.host.failed("input", "no monitor", FAILED))
    }

    fn send_inputs(&self, inputs: &[INPUT]) -> Result<()> {
        if inputs.is_empty() {
            return Ok(());
        }
        // SAFETY: every INPUT is fully initialized and the slice outlives the
        // call.
        let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
        self.forget_answers();
        if sent as usize == inputs.len() {
            Ok(())
        } else {
            let cause = format_args!("{sent} of {} events accepted", inputs.len());
            Err(self.host.failed("input · SendInput", cause, FAILED))
        }
    }
}

fn mouse(flags: MOUSE_EVENT_FLAGS, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                mouseData: data as u32,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn key(key: u16, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if extended(key) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(key),
                // SAFETY: MapVirtualKeyW only converts the code.
                wScan: unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC) } as u16,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn unicode(unit: u16, up: bool) -> INPUT {
    let mut flags = KEYEVENTF_UNICODE;
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wScan: unit,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

// The arrows share scan codes with the numeric keypad.
fn extended(key: u16) -> bool {
    [VK_LEFT, VK_UP, VK_RIGHT, VK_DOWN]
        .iter()
        .any(|k| k.0 == key)
}

/// Virtual keys for a RoomKit shortcut. Its primary modifier is Control on
/// Windows. `layout` resolves a character to a key without modifiers.
fn keys(shortcut: &str, layout: impl Fn(char) -> Option<u16>) -> Result<Vec<u16>> {
    let (modifiers, main) = parse_shortcut(shortcut).map_err(|_| FAILED)?;
    modifiers
        .iter()
        .chain([&main])
        .map(|name| {
            Ok(match name.as_str() {
                "cmd" => VK_CONTROL.0,
                "shift" => VK_SHIFT.0,
                "alt" => VK_MENU.0,
                "return" => VK_RETURN.0,
                "escape" => VK_ESCAPE.0,
                "tab" => VK_TAB.0,
                "backspace" => VK_BACK.0,
                "space" => VK_SPACE.0,
                "left" => VK_LEFT.0,
                "up" => VK_UP.0,
                "right" => VK_RIGHT.0,
                "down" => VK_DOWN.0,
                // Letter and digit virtual keys do not depend on the layout.
                single => match single.as_bytes() {
                    [c] if c.is_ascii_alphanumeric() => u16::from(c.to_ascii_uppercase()),
                    [c] => layout(char::from(*c)).ok_or(LAYOUT)?,
                    _ => return Err(FAILED),
                },
            })
        })
        .collect()
}

// A key on the foreground window's layout that needs no modifier.
fn layout_key(c: char) -> Option<u16> {
    let window = focus::foreground()?;
    // SAFETY: both calls accept any value and only read the layout.
    let scanned = unsafe {
        let thread = GetWindowThreadProcessId(window, None);
        VkKeyScanExW(u16::try_from(u32::from(c)).ok()?, GetKeyboardLayout(thread))
    };
    let [code, shift] = scanned.to_le_bytes();
    (scanned != -1 && shift == 0).then_some(u16::from(code))
}

fn chord(keys: &[u16]) -> Vec<INPUT> {
    let downs = keys.iter().map(|&k| key(k, false));
    let ups = keys.iter().rev().map(|&k| key(k, true));
    downs.chain(ups).collect()
}

fn text(chunk: &str) -> Vec<INPUT> {
    chunk
        .encode_utf16()
        .flat_map(|unit| [unicode(unit, false), unicode(unit, true)])
        .collect()
}

// Wheel notches for the requested lines, at the user's lines per notch.
fn wheel(lines: i32, per_notch: u32) -> i32 {
    let per_notch = match per_notch {
        0 | u32::MAX => 3,
        n => n.min(100) as i32,
    };
    let delta = lines.saturating_mul(WHEEL_DELTA as i32) / per_notch;
    // Positive lines scroll down, which is a negative wheel rotation.
    -if delta == 0 { lines.signum() } else { delta }
}

fn wheel_lines() -> u32 {
    let mut lines = 3u32;
    // SAFETY: SPI_GETWHEELSCROLLLINES writes one u32 to the pointer.
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some((&raw mut lines).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    lines
}

// Windows integrity levels, as the last sub-authority of the label SID.
fn integrity(process: HANDLE) -> Option<u32> {
    // SAFETY: the token handle is closed below. The buffer is sized by the
    // first call and holds a TOKEN_MANDATORY_LABEL with its trailing SID.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &raw mut token).ok()?;
        let mut size = 0;
        let _ = GetTokenInformation(token, TokenIntegrityLevel, None, 0, &raw mut size);
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        let read = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buffer.as_mut_ptr().cast()),
            size,
            &raw mut size,
        );
        let _ = CloseHandle(token);
        read.ok()?;
        let label = &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let sid = label.Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        Some(*GetSidSubAuthority(sid, u32::from(count.checked_sub(1)?)))
    }
}

// Refuse a window with a higher integrity level, or one that cannot be read.
fn controllable(window: HWND) -> Result<()> {
    let process = focus::process(window);
    // SAFETY: the process handle is closed before returning.
    let target = unsafe {
        let handle =
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).map_err(|_| ELEVATED)?;
        let level = integrity(handle);
        let _ = CloseHandle(handle);
        level
    };
    // SAFETY: the pseudo handle of the current process needs no closing.
    let own = integrity(unsafe { GetCurrentProcess() }).ok_or(FAILED)?;
    match target {
        Some(level) if level <= own => Ok(()),
        _ => Err(ELEVATED),
    }
}

/// Glide the real pointer to the target so the user sees where it acts.
pub(super) struct Glide {
    desktop: Arc<Shared>,
    to: Point,
    route: Option<Route>,
}

struct Route {
    start: POINT,
    end: POINT,
    last: POINT,
    began: Instant,
}

impl Glide {
    pub fn new(desktop: Arc<Shared>, to: Point) -> Self {
        Self {
            desktop,
            to,
            route: None,
        }
    }
}

impl Travel for Glide {
    fn advance(&mut self) -> Result<bool> {
        if super::reduced_motion() {
            // The pointer is placed just before the gesture.
            return Ok(true);
        }
        let desktop = &self.desktop;
        let monitor = desktop.monitor()?;
        let end = monitor.to_physical(self.to);
        // The target moves on the desktop if the display settings or the
        // controlled monitor change.
        let Some(route) = self.route.as_mut().filter(|route| route.end == end) else {
            let start = desktop.pointer()?;
            self.route = Some(Route {
                start,
                end,
                last: start,
                began: Instant::now(),
            });
            return Ok(false);
        };
        if !near(desktop.pointer()?, route.last, monitor.tolerance()) {
            return Err(Error::PointerMoved);
        }
        let progress = (route.began.elapsed().as_secs_f64() / TRAVEL.as_secs_f64()).min(1.);
        let eased = 1. - (1. - progress).powi(3);
        let along = |a: i32, b: i32| a + (f64::from(b - a) * eased).round() as i32;
        let next = display::reachable(POINT {
            x: along(route.start.x, route.end.x),
            y: along(route.start.y, route.end.y),
        });
        desktop.place(next)?;
        route.last = next;
        Ok(progress >= 1.)
    }
}

/// The primary button, down at one point or along a stroke. Dropping it
/// releases the button.
struct Press {
    desktop: Arc<Shared>,
    // Where the pointer must be.
    point: POINT,
    tolerance: f64,
    owner: Option<i32>,
    pressed: bool,
}

impl Press {
    fn new(desktop: &Arc<Shared>, point: POINT, tolerance: f64) -> Result<Self> {
        desktop.send_inputs(&[mouse(MOUSEEVENTF_LEFTDOWN, 0)])?;
        Ok(Self {
            desktop: desktop.clone(),
            point,
            tolerance,
            owner: desktop.identities.front(),
            pressed: true,
        })
    }

    /// False on local input or a change of foreground.
    fn undisturbed(&self) -> bool {
        !modifiers_or_escape()
            && !other_buttons()
            && pointer().is_ok_and(|p| near(p, self.point, self.tolerance))
            && self.desktop.identities.front() == self.owner
    }

    fn release(&mut self) -> Result<()> {
        self.pressed = false;
        self.desktop.send_inputs(&[mouse(MOUSEEVENTF_LEFTUP, 0)])
    }
}

struct Hold {
    press: Press,
    started: Instant,
}

impl Ongoing for Hold {
    // Releases after 650 ms, or early on local input or a focus change.
    fn poll(&mut self, _: &dyn Fn(NextKey) -> Permit) -> Result<bool> {
        if !self.press.pressed {
            return Ok(true);
        }
        let active = self.press.undisturbed();
        if active && self.started.elapsed() < HOLD {
            return Ok(false);
        }
        self.press.release().map_err(|_| Error::Interrupted)?;
        active.then_some(true).ok_or(Error::Interrupted)
    }
}

struct Drawing {
    press: Press,
    stroke: Stroke,
    monitor: Monitor,
}

impl Ongoing for Drawing {
    // Stops on the same conditions as a long press. The user's pointer can only
    // be told apart between two steps.
    fn poll(&mut self, _: &dyn Fn(NextKey) -> Permit) -> Result<bool> {
        let press = &mut self.press;
        if !press.pressed {
            return Ok(true);
        }
        let active = press.undisturbed();
        if let Some(place) = active.then(|| self.stroke.advance()).flatten() {
            press.point = self.monitor.to_physical(place);
            press.desktop.place(press.point)?;
            return Ok(false);
        }
        press.release().map_err(|_| Error::Interrupted)?;
        active.then_some(true).ok_or(Error::Interrupted)
    }
}

impl Drop for Press {
    fn drop(&mut self) {
        if self.pressed {
            let _ = self.release();
        }
    }
}

struct Text {
    desktop: Arc<Shared>,
    typing: Typing,
}

impl Ongoing for Text {
    fn poll(&mut self, permit: &dyn Fn(NextKey) -> Permit) -> Result<bool> {
        idle()?;
        let desktop = &self.desktop;
        self.typing
            .poll(permit, |part| desktop.send_inputs(&text(part)))
    }
}

impl Shared {
    pub(super) fn send(
        self: &Arc<Self>,
        gesture: &Gesture,
        still_target: &dyn Fn() -> bool,
    ) -> Result<Option<Box<dyn Ongoing>>> {
        if matches!(gesture, Gesture::Observe) {
            return Ok(None);
        }
        let monitor = self.monitor()?;
        // The point only makes sense on the monitor that the host checked.
        let check = || {
            (still_target() && self.controlled() == Some(monitor))
                .then_some(())
                .ok_or(Error::Refused)
        };
        check()?;
        gesture.validate(monitor.size).map_err(|_| FAILED)?;
        let target = gesture.point().map(|point| monitor.to_physical(point));
        // The pointer acts on the window under it, even behind the foreground.
        let receiver = match target {
            // SAFETY: WindowFromPoint takes a point by value and may return
            // null.
            Some(point) => Some(unsafe { WindowFromPoint(point) }).filter(|w| !w.is_invalid()),
            None => focus::foreground(),
        };
        controllable(receiver.ok_or(FAILED)?)?;
        idle()?;
        if let Some(target) = target {
            self.place(target)?;
            check()?;
            if !near(self.pointer()?, target, monitor.tolerance()) {
                return Err(LOCAL);
            }
        }
        let click = [mouse(MOUSEEVENTF_LEFTDOWN, 0), mouse(MOUSEEVENTF_LEFTUP, 0)];
        match gesture {
            Gesture::Observe | Gesture::Move { .. } => {}
            Gesture::Fill { .. } => return Err(Error::Refused),
            Gesture::Click { .. } => self.send_inputs(&click)?,
            Gesture::DoubleClick { .. } => self.send_inputs(&[click, click].concat())?,
            Gesture::RightClick { .. } => self.send_inputs(&[
                mouse(MOUSEEVENTF_RIGHTDOWN, 0),
                mouse(MOUSEEVENTF_RIGHTUP, 0),
            ])?,
            Gesture::Scroll { lines, .. } => {
                self.send_inputs(&[mouse(MOUSEEVENTF_WHEEL, wheel(*lines, wheel_lines()))])?;
            }
            Gesture::LongPress { x, y } => {
                let point = monitor.to_physical((*x, *y));
                return Ok(Some(Box::new(Hold {
                    press: Press::new(self, point, monitor.tolerance())?,
                    started: Instant::now(),
                })));
            }
            Gesture::Draw { points, curved } => {
                let start = target.ok_or(FAILED)?;
                let press = Press::new(self, start, monitor.tolerance())?;
                let stroke = Stroke::new(points, *curved, monitor.size).ok_or(FAILED)?;
                return Ok(Some(Box::new(Drawing {
                    press,
                    stroke,
                    monitor,
                })));
            }
            Gesture::Press { key } => self.send_inputs(&chord(&keys(key, layout_key)?))?,
            Gesture::Type { text } => {
                return Ok(Some(Box::new(Text {
                    desktop: self.clone(),
                    // Check the foreground before each character.
                    typing: Typing::new(text, 1),
                })));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_use_control_as_the_primary_modifier() {
        let us = |c| (c == '[').then_some(0xdb).or((c == ']').then_some(0xdd));
        assert_eq!(keys("cmd+shift+l", us).unwrap(), [0x11, 0x10, 0x4c]);
        assert_eq!(keys("alt+tab", us).unwrap(), [0x12, 0x09]);
        assert_eq!(keys("return", us).unwrap(), [0x0d]);
        assert_eq!(keys("cmd+1", us).unwrap(), [0x11, 0x31]);
        assert_eq!(keys("cmd+[", us).unwrap(), [0x11, 0xdb]);
        assert!(keys("cmd+cmd+l", us).is_err());
        // A French layout types [ with AltGr only. Never guess another key.
        assert_eq!(keys("cmd+[", |_| None), Err(LAYOUT));
    }

    #[test]
    fn chords_release_in_reverse_order_and_arrows_are_extended() {
        let sent: Vec<_> = chord(&[VK_CONTROL.0, VK_LEFT.0])
            .iter()
            // SAFETY: `chord` only builds keyboard inputs.
            .map(|i| unsafe { (i.Anonymous.ki.wVk.0, i.Anonymous.ki.dwFlags) })
            .collect();
        assert_eq!(
            sent,
            [
                (VK_CONTROL.0, KEYBD_EVENT_FLAGS(0)),
                (VK_LEFT.0, KEYEVENTF_EXTENDEDKEY),
                (VK_LEFT.0, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
                (VK_CONTROL.0, KEYEVENTF_KEYUP),
            ]
        );
    }

    #[test]
    fn text_is_sent_as_utf16_units_without_the_keyboard_layout() {
        let units: Vec<_> = text("é€😀")
            .iter()
            // SAFETY: `text` only builds keyboard inputs.
            .map(|i| unsafe { (i.Anonymous.ki.wScan, i.Anonymous.ki.dwFlags) })
            .collect();
        let down = KEYEVENTF_UNICODE;
        let up = KEYEVENTF_UNICODE | KEYEVENTF_KEYUP;
        assert_eq!(
            units,
            [
                (0xe9, down),
                (0xe9, up),
                (0x20ac, down),
                (0x20ac, up),
                (0xd83d, down),
                (0xd83d, up),
                (0xde00, down),
                (0xde00, up),
            ]
        );
    }

    #[test]
    fn scrolling_follows_the_lines_per_notch_setting() {
        assert_eq!(wheel(3, 3), -120, "one notch down");
        assert_eq!(wheel(-3, 3), 120, "one notch up");
        assert_eq!(wheel(5, 3), -200);
        assert_eq!(wheel(1, 1), -120);
        assert_eq!(wheel(2, 0), -80, "unset falls back to three lines");
        assert_eq!(wheel(2, u32::MAX), -80, "page scrolling falls back too");
        assert_eq!(wheel(1, 100), -1, "never rounds to nothing");
    }
}
