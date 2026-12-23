//! A text typed in short steps, so that the host can stop between two of them.
use crate::{Error, NextKey, Permit, Result};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// The rest of a text. Every key is up between two steps.
pub(crate) struct Typing {
    // It can be a password: clear it when it is no longer needed.
    text: Zeroizing<String>,
    typed: usize,
    // Longest part sent at once, in bytes. One character is always allowed.
    limit: usize,
    last: Instant,
    // Since when the application does not name the control of the next key.
    unanswered: Option<Instant>,
}

// A line break can act as Enter in some applications.
fn activates(c: char) -> bool {
    matches!(c, ' ' | '\n' | '\r')
}

impl Typing {
    pub fn new(text: &str, limit: usize) -> Self {
        Self {
            text: Zeroizing::new(text.to_owned()),
            typed: 0,
            limit,
            last: Instant::now(),
            unanswered: None,
        }
    }

    // A key that can activate a control only starts a part, so the host is
    // asked just before it.
    fn next(&self) -> Option<(NextKey, &str)> {
        let rest = self.text.get(self.typed..)?;
        let mut chars = rest.char_indices();
        let (_, first) = chars.next()?;
        let end = chars
            .map(|(at, c)| (at + c.len_utf8(), c))
            .take_while(|&(end, c)| end <= self.limit && !activates(c))
            .last()
            .map_or(first.len_utf8(), |(end, _)| end);
        let key = if activates(first) {
            NextKey::Activating
        } else {
            NextKey::Text
        };
        Some((key, rest.get(..end)?))
    }

    /// Type for one step. True when nothing is left. `send` presses and
    /// releases the keys of one part.
    pub fn poll(
        &mut self,
        permit: &dyn Fn(NextKey) -> Permit,
        mut send: impl FnMut(&str) -> Result<()>,
    ) -> Result<bool> {
        // The host draws and listens between two steps.
        const STEP: Duration = Duration::from_millis(16);
        // The last character can move the keyboard to a button. Give the
        // application some time to tell before a space activates it.
        const SETTLE: Duration = Duration::from_millis(10);
        const PATIENCE: Duration = Duration::from_secs(2);
        let start = Instant::now();
        while start.elapsed() < STEP {
            let Some((key, part)) = self.next() else {
                break;
            };
            if key == NextKey::Activating {
                std::thread::sleep(SETTLE.saturating_sub(self.last.elapsed()));
            }
            match permit(key) {
                Permit::Send => {}
                Permit::Stop => return Err(Error::Refused),
                Permit::Wait => {
                    let since = self.unanswered.get_or_insert_with(Instant::now);
                    if since.elapsed() > PATIENCE {
                        return Err(Error::Unidentified);
                    }
                    break;
                }
            }
            let end = self.typed + part.len();
            let sent = send(part);
            // A part that failed can still have been typed.
            self.typed = end;
            self.unanswered = None;
            sent?;
            self.last = Instant::now();
        }
        Ok(self.typed == self.text.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn parts(text: &str, limit: usize) -> Vec<(NextKey, String)> {
        let asked = RefCell::new(vec![]);
        let mut parts = vec![];
        let mut typing = Typing::new(text, limit);
        let permit = |key| {
            asked.borrow_mut().push(key);
            Permit::Send
        };
        while !typing
            .poll(&permit, |part| {
                parts.push(part.to_owned());
                Ok(())
            })
            .unwrap()
        {}
        asked.into_inner().into_iter().zip(parts).collect()
    }

    #[test]
    fn only_a_key_that_can_activate_a_button_waits_for_its_name() {
        use NextKey::{Activating, Text};
        let own = |list: &[(NextKey, &str)]| -> Vec<_> {
            list.iter().map(|&(k, s)| (k, s.to_owned())).collect()
        };
        assert_eq!(
            parts("a b\n", 1),
            own(&[
                (Text, "a"),
                (Activating, " "),
                (Text, "b"),
                (Activating, "\n")
            ])
        );
        // A longer part never hides such a key after other characters.
        assert_eq!(
            parts("one two\n\nthree", 20),
            own(&[
                (Text, "one"),
                (Activating, " two"),
                (Activating, "\n"),
                (Activating, "\nthree"),
            ])
        );
    }

    #[test]
    fn parts_keep_characters_intact_within_the_limit() {
        let text = "1234567890123456789🌵".repeat(3);
        let parts = parts(&text, 20);
        assert!(parts.iter().all(|(_, part)| part.len() <= 20));
        assert_eq!(
            parts.iter().map(|(_, p)| p.as_str()).collect::<String>(),
            text
        );
        // A single character can be longer than the limit.
        assert_eq!(super::tests::parts("🌵é", 1).len(), 2);
    }

    #[test]
    fn a_space_is_held_back_while_the_application_does_not_answer() {
        let sent = RefCell::new(String::new());
        let send = |part: &str| {
            sent.borrow_mut().push_str(part);
            Ok(())
        };
        let mut typing = Typing::new("a b", 1);
        let unnamed = |key| match key {
            NextKey::Text => Permit::Send,
            NextKey::Activating => Permit::Wait,
        };
        assert_eq!(typing.poll(&unnamed, send), Ok(false));
        assert_eq!(*sent.borrow(), "a", "the space waits");
        typing.unanswered = Some(Instant::now() - Duration::from_secs(3));
        assert_eq!(typing.poll(&unnamed, send), Err(Error::Unidentified));
        assert_eq!(typing.poll(&|_| Permit::Stop, send), Err(Error::Refused));
        assert_eq!(*sent.borrow(), "a");
    }
}
