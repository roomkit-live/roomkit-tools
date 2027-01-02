//! The contract between a host and the desktop that it supervises.
use crate::{
    DesktopWindow, DisplayArea, Error, FrameReader, Labels, Result, gestures::Gesture,
    raw_window_handle::RawWindowHandle,
};
use std::fmt::Debug;

/// A pixel of the last frame, from the top left corner of the display.
pub type Point = (u32, u32);

/// The application that has the foreground. A process on macOS, and an opaque
/// negative number elsewhere, where one process can own unrelated windows.
/// Only compare it with another one from the same backend.
pub type AppId = i32;

/// What the user can grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    /// Read the screen.
    Screen,
    /// Use the pointer and the keyboard.
    Input,
}

/// What the user has granted so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Access {
    /// Frames can be read.
    pub screen: bool,
    /// Gestures can be sent.
    pub input: bool,
    /// The system is asking the user.
    pub pending: bool,
    /// Why the last request failed.
    pub failure: Option<Error>,
}

/// What the next key of a text can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextKey {
    /// Only add to the text.
    Text,
    /// Activate the control that has the keyboard, as a space or a line break
    /// does on a button. The host must read that control first.
    Activating,
}

/// The host's decision about the next key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permit {
    /// Send it.
    Send,
    /// Ask again at the next step. The application is too busy to name the
    /// control. After two seconds the text ends with [`Error::Unidentified`].
    Wait,
    /// End the text with [`Error::Refused`].
    Stop,
}

/// The pointer on its way to a target, visible to the user.
pub trait Travel {
    /// Move for one frame. True when the gesture can begin.
    ///
    /// # Errors
    /// Stops when the user moves the pointer or presses a button.
    fn advance(&mut self) -> Result<bool>;
}

/// An input that takes several steps: a long press, a stroke or a text. Dropping
/// it sends nothing more and leaves no key or button down.
pub trait Ongoing {
    /// Do the next part, in at most a few frames. True when it is complete.
    /// `permit` is asked before each part of a text.
    ///
    /// # Errors
    /// Stops on local input, a change of foreground or a refusal. What was
    /// already sent stays.
    fn poll(&mut self, permit: &dyn Fn(NextKey) -> Permit) -> Result<bool>;
}

/// The visible desktop of the user, controlled by one host.
///
/// Call it from the host's UI thread, except for [`Self::reader`], and never
/// from an asynchronous task: several methods wait for another application, for
/// at most a few hundred milliseconds. The methods with a default body describe
/// what a system may not offer.
pub trait ForegroundBackend: Debug + Send + Sync {
    /// The input driver and its version, for diagnostics.
    fn driver(&self) -> &'static str;

    /// The system and desktop environment, for diagnostics. No version, host
    /// name or user detail.
    fn platform(&self) -> &'static str {
        std::env::consts::OS
    }

    /// What the user has granted.
    fn access(&self) -> Access;

    /// Ask the user for access, in a system dialog or its settings. Returns at
    /// once. One dialog can grant both capabilities.
    fn request_access(&self, _capability: Capability) {}

    /// Use the access granted in an earlier run, without a dialog.
    fn resume_access(&self) {}

    /// The application with the foreground. None while the host has it.
    fn foreground(&self) -> Option<AppId>;

    /// The name of the application in front, for the user or a journal. None if
    /// it is unknown. A backend may forget it once another one comes forward.
    fn application_name(&self, _app: AppId) -> Option<String> {
        None
    }

    /// The application that has the keyboard, which can be a system panel in
    /// front of [`Self::foreground`].
    fn keyboard_owner(&self) -> Option<AppId> {
        self.foreground()
    }

    /// Give the keyboard back to an application after the host took it. Never
    /// takes it from another application.
    fn restore(&self, app: Option<AppId>);

    /// Give the keyboard to the empty desktop, after the last application
    /// closed without a successor. False if it was not requested.
    fn restore_desktop(&self) -> bool {
        false
    }

    /// Whether the application or window behind this identity is gone.
    fn exited(&self, _app: AppId) -> bool {
        false
    }

    /// Whether the foreground application shows a modal dialog or a sheet.
    fn has_modal_dialog(&self, _app: AppId) -> bool {
        false
    }

    /// Name the host's main window, once, before any other call. Linux finds
    /// the foreground and returns the keyboard through it. With `background`,
    /// the window opens without taking the keyboard where the desktop allows
    /// it. False if the window cannot be used or is not needed.
    fn attach_window(&self, _window: RawWindowHandle, _background: bool) -> bool {
        false
    }

    /// While `passive`, a click on the host's window leaves the keyboard to the
    /// application. Only GNOME needs it.
    fn set_passive(&self, _passive: bool) {}

    /// Take the keyboard for a prompt. False if the host's window toolkit has
    /// to do it.
    fn take_keyboard(&self) -> bool {
        false
    }

    /// Whether the host's window has the keyboard. None if its toolkit knows.
    fn has_keyboard(&self) -> Option<bool> {
        None
    }

    /// Whether Tab is physically down, to ignore a press that began before a
    /// prompt was shown.
    fn tab_held(&self) -> bool;

    /// Whether the user asked the system for less animation.
    fn reduced_motion(&self) -> bool;

    /// The controlled display among the host's windows. None if it is the main
    /// display of the window toolkit, or before access is granted.
    fn display(&self) -> Option<DisplayArea> {
        None
    }

    /// Control the display that shows the foreground window instead of the main
    /// one, or stop doing so. False if this system cannot, and then nothing
    /// changes.
    ///
    /// The model then receives the image of any display, so obtain consent for
    /// all of them. The controlled display can change between a frame and a
    /// gesture, and a [`Point`] means nothing on another one. Before each
    /// gesture, and in its `still_target`, compare [`Frame::display`] with
    /// [`Self::display`].
    ///
    /// [`Frame::display`]: crate::Frame::display
    fn follow_foreground(&self, _follow: bool) -> bool {
        false
    }

    /// Start reading frames, on the calling thread. The host's own windows can
    /// be hidden from other captures until the reader is dropped.
    fn reader(&self) -> Box<dyn FrameReader>;

    /// The names of the control at a point. Never looks for another one.
    fn labels_at(&self, point: Point) -> Labels;

    /// The names of the control that has the keyboard, and whether it hides what
    /// is typed.
    fn focused_labels(&self) -> Labels;

    /// Whether the control that has the keyboard takes a text. Elsewhere, the
    /// key that erases a character can delete what is selected. None if the
    /// application did not answer in time, or on a system that does not tell.
    fn focused_text(&self) -> Option<bool> {
        None
    }

    /// A button of the system at this point: a menu bar item, a dock or a
    /// taskbar button. The value changes with the button or its place, so it
    /// can be compared later even if the rest of the screen changed.
    fn system_item(&self, _point: Point) -> Option<u64> {
        None
    }

    /// The owner of the panel at this point, and what was hit inside it.
    fn panel_hit(&self, _point: Point) -> Option<(AppId, Option<u64>)> {
        None
    }

    /// The owner of the window whose close button is at this point.
    fn close_owner(&self, _point: Point) -> Option<AppId> {
        None
    }

    /// An enabled button of a document sheet, with the only matching window.
    fn sheet_button(
        &self,
        _point: Point,
        _windows: &[DesktopWindow],
    ) -> Option<(DesktopWindow, u64)> {
        None
    }

    /// Whether the point is on the Quit menu item of the application.
    fn quit_menu_item(&self, _app: AppId, _point: Point) -> bool {
        false
    }

    /// Prepare to move the pointer to a target. Nothing moves before the first
    /// [`Travel::advance`].
    fn travel(&self, to: Point) -> Box<dyn Travel>;

    /// Send one gesture that the host authorized. `still_target` checks the
    /// target again and can run several times, including after the pointer has
    /// moved. Poll the returned input until it is complete. An observation
    /// sends nothing.
    ///
    /// # Errors
    /// Rejects an invalid gesture, a changed target and local input. The
    /// gesture may have been partly delivered.
    fn begin(
        &self,
        gesture: &Gesture,
        app: AppId,
        still_target: &dyn Fn() -> bool,
    ) -> Result<Option<Box<dyn Ongoing>>>;
}
