//! Pointer and keyboard events, through the portal session of the frames.
use super::{PortalForeground, portal::Portal};
use crate::{
    Error, NextKey, Ongoing, Permit, Point, Result, Travel,
    gestures::{Gesture, parse_shortcut},
    typing::Typing,
};
use roomkit_tools_cua::stroke::{Place, Stroke};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use zbus::zvariant::Value;

type Options = HashMap<&'static str, Value<'static>>;
const FAILED: Error = Error::Input;
const LEFT: i32 = 0x110;
const RIGHT: i32 = 0x111;

impl Portal {
    fn notify<B: serde::Serialize + zbus::zvariant::Type>(
        &self,
        method: &str,
        body: B,
    ) -> Result<()> {
        let step = || format!("input · {method}");
        self.runtime.block_on(async {
            tokio::time::timeout(
                Duration::from_millis(300),
                self.remote.call::<_, _, ()>(method, &body),
            )
            .await
            .map_err(self.host.logged(step(), FAILED))?
            .map_err(self.host.logged(step(), FAILED))
        })
    }
    pub(super) fn motion<T: Into<f64>>(&self, point: (T, T)) -> Result<()> {
        let motion = self.pointer.motion(point).ok_or_else(|| {
            self.host
                .failed("input · pointer", "no stream size yet", FAILED)
        })?;
        let (x, y) = motion.absolute;
        self.notify(
            "NotifyPointerMotionAbsolute",
            (&self.path, Options::new(), self.monitor.node, x, y),
        )?;
        let (dx, dy) = motion.remaining;
        if dx != 0.0 || dy != 0.0 {
            self.notify("NotifyPointerMotion", (&self.path, Options::new(), dx, dy))?;
        }
        Ok(())
    }
    fn button(&self, button: i32, down: bool) -> Result<()> {
        self.notify(
            "NotifyPointerButton",
            (&self.path, Options::new(), button, u32::from(down)),
        )
    }
    fn key(&self, keysym: i32, down: bool) -> Result<()> {
        self.notify(
            "NotifyKeyboardKeysym",
            (&self.path, Options::new(), keysym, u32::from(down)),
        )
    }
    fn chord(&self, keys: &[i32]) -> Result<()> {
        hold(keys, &|key, down| self.key(key, down))
    }
    fn click(&self, button: i32) -> Result<()> {
        hold(&[button], &|button, down| self.button(button, down))
    }
}

// Press the keys in order and release them all. A press that got no answer can
// still have happened, and a release without an answer is sent again.
fn hold(keys: &[i32], send: &impl Fn(i32, bool) -> Result<()>) -> Result<()> {
    let Some((&key, rest)) = keys.split_first() else {
        return Ok(());
    };
    let pressed = send(key, true).and_then(|()| hold(rest, send));
    let released = send(key, false).or_else(|_| send(key, false));
    pressed.and(released)
}

fn keys(shortcut: &str) -> Result<Vec<i32>> {
    let (modifiers, key) = parse_shortcut(shortcut).map_err(|_| FAILED)?;
    modifiers
        .iter()
        .chain([&key])
        .map(|key| {
            Ok(match key.as_str() {
                "cmd" => 0xffe3, // RoomKit's primary shortcut modifier is Control on Linux.
                "shift" => 0xffe1,
                "alt" => 0xffe9,
                "return" => 0xff0d,
                "escape" => 0xff1b,
                "tab" => 0xff09,
                "backspace" => 0xff08,
                "space" => 32,
                "left" => 0xff51,
                "up" => 0xff52,
                "right" => 0xff53,
                "down" => 0xff54,
                _ if key.len() == 1 => i32::from(key.as_bytes()[0]),
                _ => return Err(FAILED),
            })
        })
        .collect()
}

fn unicode_key(c: char) -> i32 {
    xkeysym::Keysym::from_char(c).raw() as i32
}

/// The portal places the pointer at once. The application needs some time to
/// react to it before the gesture.
pub(super) struct Jump {
    desktop: PortalForeground,
    to: Point,
    moved: Option<Instant>,
}

impl Jump {
    pub fn new(desktop: PortalForeground, to: Point) -> Self {
        Self {
            desktop,
            to,
            moved: None,
        }
    }
}

impl Travel for Jump {
    fn advance(&mut self) -> Result<bool> {
        if let Some(moved) = self.moved {
            return Ok(moved.elapsed() >= Duration::from_millis(40));
        }
        self.desktop.shared.portal()?.motion(self.to)?;
        self.moved = Some(Instant::now());
        Ok(false)
    }
}

/// A session kept open, with its runtime, until an input is complete.
struct Session {
    portal: Arc<Portal>,
    _desktop: PortalForeground,
}

/// The left button, down until it is released or dropped.
struct Press {
    session: Session,
    pressed: bool,
}

impl Press {
    fn new(session: Session) -> Result<Self> {
        // A press without an answer can still have happened. Dropping the
        // guard releases it.
        let press = Self {
            session,
            pressed: true,
        };
        press.session.portal.button(LEFT, true)?;
        Ok(press)
    }

    fn release(&mut self) -> Result<()> {
        self.session.portal.button(LEFT, false)?;
        self.pressed = false;
        Ok(())
    }
}

struct Hold {
    press: Press,
    start: Instant,
}

impl Ongoing for Hold {
    fn poll(&mut self, _: &dyn Fn(NextKey) -> Permit) -> Result<bool> {
        if self.start.elapsed() < Duration::from_millis(650) {
            return Ok(false);
        }
        self.press.release().map_err(|_| Error::Interrupted)?;
        Ok(true)
    }
}

struct Drawing {
    press: Press,
    stroke: Stroke,
}

impl Ongoing for Drawing {
    fn poll(&mut self, _: &dyn Fn(NextKey) -> Permit) -> Result<bool> {
        let step: Option<Place> = self.stroke.advance();
        match step {
            Some(place) => self.press.session.portal.motion(place),
            None => self.press.release(),
        }
        .map_err(|_| Error::Interrupted)?;
        Ok(step.is_none())
    }
}

impl Drop for Press {
    fn drop(&mut self) {
        if self.pressed {
            let _ = self.release().or_else(|_| self.release());
        }
    }
}

struct Text {
    session: Session,
    typing: Typing,
}

impl Ongoing for Text {
    fn poll(&mut self, permit: &dyn Fn(NextKey) -> Permit) -> Result<bool> {
        let portal = &self.session.portal;
        self.typing.poll(permit, |part| {
            part.chars()
                .try_for_each(|c| portal.chord(&[unicode_key(c)]))
        })
    }
}

impl PortalForeground {
    pub(super) fn send(
        &self,
        gesture: &Gesture,
        still_target: &dyn Fn() -> bool,
    ) -> Result<Option<Box<dyn Ongoing>>> {
        if matches!(gesture, Gesture::Observe) {
            return Ok(None);
        }
        let check = || still_target().then_some(()).ok_or(Error::Refused);
        let portal = self.shared.portal()?;
        check()?;
        gesture.validate(portal.monitor.size).map_err(|_| FAILED)?;
        if let Some(point) = gesture.point() {
            portal.motion(point)?;
            check()?;
        }
        let session = || Session {
            portal: portal.clone(),
            _desktop: self.clone(),
        };
        match gesture {
            Gesture::Observe | Gesture::Move { .. } => {}
            Gesture::Fill { .. } => return Err(Error::Refused),
            Gesture::Click { .. } => portal.click(LEFT)?,
            Gesture::RightClick { .. } => portal.click(RIGHT)?,
            Gesture::DoubleClick { .. } => {
                portal.click(LEFT)?;
                portal.click(LEFT)?;
            }
            Gesture::Scroll { lines, .. } => portal.notify(
                "NotifyPointerAxisDiscrete",
                (&portal.path, Options::new(), 0u32, *lines),
            )?,
            Gesture::LongPress { .. } => {
                return Ok(Some(Box::new(Hold {
                    press: Press::new(session())?,
                    start: Instant::now(),
                })));
            }
            Gesture::Draw { points, curved } => {
                let press = Press::new(session())?;
                let size = portal.monitor.size;
                let stroke = Stroke::new(points, *curved, size).ok_or(FAILED)?;
                return Ok(Some(Box::new(Drawing { press, stroke })));
            }
            Gesture::Press { key } => portal.chord(&keys(key)?)?,
            Gesture::Type { text } => {
                let symbols: Vec<_> = text.chars().map(unicode_key).collect();
                let window = self.shared.window.get();
                if window.and_then(|w| w.supports(&symbols)) != Some(true) {
                    return Err(Error::TextLayout);
                }
                return Ok(Some(Box::new(Text {
                    session: session(),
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
    fn shortcuts_and_text_use_xkb_keysyms() {
        assert_eq!(keys("cmd+shift+l").unwrap(), [0xffe3, 0xffe1, 108]);
        assert_eq!(keys("return").unwrap(), [0xff0d]);
        assert!(keys("cmd+cmd+l").is_err());
        assert_eq!(unicode_key('é'), 233);
        assert_eq!(unicode_key('€'), 0x20ac);
    }

    #[test]
    fn every_key_is_released_when_the_desktop_does_not_answer() {
        use std::cell::RefCell;
        let shortcut = keys("cmd+shift+l").unwrap();
        let events = |failure: Option<(i32, bool)>| {
            let (sent, failure) = (RefCell::new(vec![]), RefCell::new(failure));
            let result = hold(&shortcut, &|key, down| {
                sent.borrow_mut().push((key, down));
                let mut failure = failure.borrow_mut();
                if *failure == Some((key, down)) {
                    *failure = None;
                    return Err(FAILED);
                }
                Ok(())
            });
            (result.is_ok(), sent.into_inner())
        };
        let [ctrl, shift, l] = [0xffe3, 0xffe1, 108];
        let complete = [
            (ctrl, true),
            (shift, true),
            (l, true),
            (l, false),
            (shift, false),
            (ctrl, false),
        ];
        assert_eq!(events(None), (true, complete.to_vec()));
        let press = [(ctrl, true), (shift, true), (shift, false), (ctrl, false)];
        assert_eq!(events(Some((shift, true))), (false, press.to_vec()));
        let mut release = complete.to_vec();
        release.insert(5, (shift, false));
        assert_eq!(events(Some((shift, false))), (true, release));
    }
}
