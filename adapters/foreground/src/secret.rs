//! Type a secret, but only into a field that hides it.
use crate::{AppId, Error, ForegroundBackend, NextKey, Ongoing, Permit, Result, gestures::Gesture};
use std::{cell::Cell, fmt};
use zeroize::Zeroize;

/// A secret on its way to the control that has the keyboard. Every part is sent
/// only if that control says that it hides what is typed, as a password field
/// does. Dropping it types nothing more. What was already typed stays.
///
/// The check comes just before each part, so an application that moves the
/// keyboard at that very moment can still receive one. The input driver and the
/// system keep their own copies of the text for a short time.
pub struct Filling<'a> {
    desktop: &'a dyn ForegroundBackend,
    input: Option<Box<dyn Ongoing>>,
}

impl fmt::Debug for Filling<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Filling").finish_non_exhaustive()
    }
}

impl<'a> Filling<'a> {
    /// Prepare to type `value`, one line of at most 1024 bytes, after the person
    /// approved it. `still_target` is the host's own check, as in
    /// [`ForegroundBackend::begin`]. Poll the result until it is complete.
    ///
    /// # Errors
    /// Returns [`Error::NotHidden`] if the control shows what is typed,
    /// [`Error::Unidentified`] if the application does not answer, and the errors
    /// of [`ForegroundBackend::begin`].
    pub fn begin(
        desktop: &'a dyn ForegroundBackend,
        value: &str,
        app: AppId,
        still_target: &dyn Fn() -> bool,
    ) -> Result<Self> {
        let refusal = Cell::new(None);
        let target = || {
            still_target() && {
                refusal.set(match field(desktop) {
                    Permit::Send => None,
                    Permit::Wait => Some(Error::Unidentified),
                    Permit::Stop => Some(Error::NotHidden),
                });
                refusal.get().is_none()
            }
        };
        let mut gesture = Gesture::Type { text: value.into() };
        let input = desktop.begin(&gesture, app, &target);
        if let Gesture::Type { text } = &mut gesture {
            text.zeroize();
        }
        let input = input.map_err(|error| explain(error, refusal.get()))?;
        Ok(Self { desktop, input })
    }
}

impl Ongoing for Filling<'_> {
    fn poll(&mut self, permit: &dyn Fn(NextKey) -> Permit) -> Result<bool> {
        let Self { desktop, input } = self;
        let Some(input) = input else { return Ok(true) };
        let refusal = Cell::new(None);
        // Last, just before the keys.
        let hidden = |key| match permit(key) {
            Permit::Send => {
                let answer = field(*desktop);
                if answer == Permit::Stop {
                    refusal.set(Some(Error::NotHidden));
                }
                answer
            }
            answer => answer,
        };
        input
            .poll(&hidden)
            .map_err(|error| explain(error, refusal.get()))
    }
}

fn field(desktop: &dyn ForegroundBackend) -> Permit {
    let labels = desktop.focused_labels();
    if labels.secure {
        Permit::Send
    } else if labels.answered {
        Permit::Stop
    } else {
        Permit::Wait
    }
}

fn explain(error: Error, refusal: Option<Error>) -> Error {
    refusal.filter(|_| error == Error::Refused).unwrap_or(error)
}

#[cfg(all(
    test,
    any(target_os = "macos", target_os = "linux", target_os = "windows")
))]
mod tests {
    use super::*;
    use crate::{Access, FrameReader, Labels, Point, Travel, typing::Typing};
    use std::sync::{Arc, Mutex};

    // Types into memory. The keyboard is in the first field, and each part that
    // is typed moves it to the next one.
    #[derive(Debug)]
    struct Fake {
        fields: Vec<Labels>,
        typed: Arc<Mutex<Vec<String>>>,
    }

    impl Fake {
        fn new(fields: &[Labels]) -> Self {
            Self {
                fields: fields.to_vec(),
                typed: Arc::default(),
            }
        }
        fn typed(&self) -> String {
            self.typed.lock().unwrap().concat()
        }
    }

    struct Keys(Typing, Arc<Mutex<Vec<String>>>);

    impl Ongoing for Keys {
        fn poll(&mut self, permit: &dyn Fn(NextKey) -> Permit) -> Result<bool> {
            self.0.poll(permit, |part| {
                self.1.lock().unwrap().push(part.to_owned());
                Ok(())
            })
        }
    }

    impl ForegroundBackend for Fake {
        fn driver(&self) -> &'static str {
            "fake"
        }
        fn access(&self) -> Access {
            Access::default()
        }
        fn foreground(&self) -> Option<AppId> {
            Some(1)
        }
        fn restore(&self, _: Option<AppId>) {}
        fn tab_held(&self) -> bool {
            false
        }
        fn reduced_motion(&self) -> bool {
            true
        }
        fn reader(&self) -> Box<dyn FrameReader> {
            unreachable!("a text needs no image")
        }
        fn labels_at(&self, _: Point) -> Labels {
            unreachable!("only the keyboard matters")
        }
        fn focused_labels(&self) -> Labels {
            let now = self.typed.lock().unwrap().len();
            self.fields[now.min(self.fields.len() - 1)].clone()
        }
        fn travel(&self, _: Point) -> Box<dyn Travel> {
            unreachable!("a text has no pointer")
        }
        fn begin(
            &self,
            gesture: &Gesture,
            _: AppId,
            still_target: &dyn Fn() -> bool,
        ) -> Result<Option<Box<dyn Ongoing>>> {
            let Gesture::Type { text } = gesture else {
                unreachable!("only a text")
            };
            if !still_target() {
                return Err(Error::Refused);
            }
            let typing = Typing::new(text, 4);
            Ok(Some(Box::new(Keys(typing, self.typed.clone()))))
        }
    }

    fn password() -> Labels {
        Labels {
            secure: true,
            ..Labels::known(vec!["Password".into()])
        }
    }

    fn fill(desktop: &Fake, value: &str, permit: Permit) -> Result<()> {
        let mut filling = Filling::begin(desktop, value, 1, &|| true)?;
        while !filling.poll(&|_| permit)? {}
        Ok(())
    }

    #[test]
    fn a_secret_is_typed_whole_into_a_field_that_hides_it() {
        let desktop = Fake::new(&[password()]);
        fill(&desktop, "pass word é", Permit::Send).unwrap();
        assert_eq!(desktop.typed(), "pass word é");
    }

    #[test]
    fn nothing_is_typed_where_the_text_could_be_read() {
        let shown = Labels::known(vec!["Search".into()]);
        for (field, reason) in [
            (shown, Error::NotHidden),
            (Labels::unanswered(), Error::Unidentified),
        ] {
            let desktop = Fake::new(&[field]);
            assert_eq!(fill(&desktop, "password", Permit::Send), Err(reason));
            assert_eq!(desktop.typed(), "");
        }
        // The host's own refusal keeps its name.
        let desktop = Fake::new(&[password()]);
        let refused = Filling::begin(&desktop, "password", 1, &|| false);
        assert_eq!(refused.map(|_| ()), Err(Error::Refused));
        assert_eq!(
            fill(&desktop, "password", Permit::Stop),
            Err(Error::Refused)
        );
        assert_eq!(desktop.typed(), "");
    }

    #[test]
    fn it_stops_when_the_keyboard_leaves_the_hidden_field() {
        let shown = Labels::known(vec!["Search".into()]);
        let desktop = Fake::new(&[password(), shown]);
        let stopped = fill(&desktop, "password", Permit::Send);
        assert_eq!(stopped, Err(Error::NotHidden));
        assert_eq!(desktop.typed(), "pass");
    }
}
