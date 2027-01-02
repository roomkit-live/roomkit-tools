//! Windows, through Win32 and UI Automation.
//!
//! The backend controls one monitor at a time: the primary one, or the one that
//! shows the foreground window if the host asks for it. Screenshots use its
//! logical pixels, like macOS points, and exclude the host's own windows. Window
//! bounds, the pointer and input use physical pixels and are converted at this
//! boundary. Windows asks for no permission, so consent stays with the host.
mod capture;
mod display;
mod focus;
mod input;
mod inspect;

use crate::{
    Access, AppId, DisplayArea, ForegroundBackend, FrameReader, Host, Labels, Ongoing, Point,
    Result, Travel, gestures::Gesture,
};
use focus::Identities;
use inspect::Questions;
use std::{
    fmt,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_TAB;

/// The primary monitor, or the one of the foreground window. Clones share this
/// choice, the known windows and one UI Automation thread, which starts at the
/// first question.
#[derive(Clone)]
pub struct Win32Foreground(Arc<Shared>);

struct Shared {
    host: Host,
    identities: Identities,
    /// Control the monitor of the foreground window.
    follows: AtomicBool,
    questions: OnceLock<Option<Questions>>,
}

impl Shared {
    fn new(host: Host) -> Self {
        Self {
            host,
            identities: Identities::default(),
            follows: AtomicBool::new(false),
            questions: OnceLock::new(),
        }
    }

    #[cfg(test)]
    fn test() -> Self {
        Self::new(Host::test())
    }
}

impl Win32Foreground {
    /// Nothing is read or started yet.
    ///
    /// # Errors
    /// None on this system.
    pub fn new(host: Host) -> std::io::Result<Self> {
        Ok(Self(Arc::new(Shared::new(host))))
    }
}

impl fmt::Debug for Win32Foreground {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Win32Foreground").finish_non_exhaustive()
    }
}

impl ForegroundBackend for Win32Foreground {
    fn driver(&self) -> &'static str {
        "win32-sendinput"
    }

    // Windows grants screen capture and input to every desktop application.
    fn access(&self) -> Access {
        Access {
            screen: true,
            input: true,
            ..Access::default()
        }
    }

    fn foreground(&self) -> Option<AppId> {
        self.0.identities.front()
    }

    fn application_name(&self, app: AppId) -> Option<String> {
        self.0.identities.application_name(app)
    }

    fn restore(&self, app: Option<AppId>) {
        self.0.restore(app);
    }

    fn restore_desktop(&self) -> bool {
        self.0.restore_desktop()
    }

    fn exited(&self, app: AppId) -> bool {
        self.0.identities.exited(app)
    }

    fn tab_held(&self) -> bool {
        input::down(VK_TAB.0)
    }

    fn reduced_motion(&self) -> bool {
        reduced_motion()
    }

    fn display(&self) -> Option<DisplayArea> {
        Some(self.0.controlled()?.area())
    }

    fn follow_foreground(&self, follow: bool) -> bool {
        self.0.follows.store(follow, Ordering::Relaxed);
        true
    }

    fn reader(&self) -> Box<dyn FrameReader> {
        Box::new(capture::Capture::new(self.0.clone()))
    }

    fn labels_at(&self, point: Point) -> Labels {
        self.0.button_labels(point)
    }

    fn focused_labels(&self) -> Labels {
        self.0.focused_labels()
    }

    fn system_item(&self, point: Point) -> Option<u64> {
        self.0.taskbar_button(point)
    }

    fn travel(&self, to: Point) -> Box<dyn Travel> {
        Box::new(input::Glide::new(self.0.clone(), to))
    }

    fn begin(
        &self,
        gesture: &Gesture,
        _: AppId,
        still_target: &dyn Fn() -> bool,
    ) -> Result<Option<Box<dyn Ongoing>>> {
        self.0.send(gesture, still_target)
    }
}

/// The system "Show animations in Windows" preference.
fn reduced_motion() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut enabled = windows::core::BOOL(1);
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the pointer.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && !enabled.as_bool()
}
