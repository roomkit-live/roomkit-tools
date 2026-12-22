//! Linux, through the XDG desktop portal, PipeWire, X11 and AT-SPI.
//!
//! One user grant covers the monitor, the pointer and the keyboard. It lasts as
//! long as the backend. A frame reader belongs to one request. Revocation stops
//! pending input as well as capture.
mod cause;
mod display;
mod focus;
mod input;
mod inspect;
mod pointer;
mod portal;
mod video;

use crate::{
    Access, AppId, Capability, DisplayArea, Error, ForegroundBackend, FrameReader, Host, Labels,
    Ongoing, Point, Result, Travel,
    gestures::Gesture,
    raw_window_handle::{RawWindowHandle, XlibWindowHandle},
};
use focus::HostWindow;
use futures_util::StreamExt;
use inspect::Active;
use portal::Portal;
use std::{
    fmt,
    sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError},
    time::Duration,
};
use tokio::runtime::Runtime;

/// The monitor that the user shares through the desktop portal. Clones share
/// the grant.
#[derive(Clone)]
pub struct PortalForeground {
    shared: Arc<Shared>,
    // Its tasks end with the last clone. They hold `shared` only.
    runtime: Arc<Runtime>,
}

/// What the calls share with the tasks in the background.
struct Shared {
    host: Host,
    grant: Mutex<Grant>,
    window: OnceLock<HostWindow>,
    active: Mutex<Active>,
}

enum Grant {
    Missing,
    Pending,
    Given(Arc<Portal>),
    Failed(Error),
}

fn gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .is_ok_and(|s| s.split(':').any(|d| d.eq_ignore_ascii_case("GNOME")))
}

// A panic in another thread must not keep the desktop from releasing a key.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn portal(&self) -> Result<Arc<Portal>> {
        match &*lock(&self.grant) {
            Grant::Given(portal) => Ok(portal.clone()),
            _ => Err(Error::Capture),
        }
    }

    /// Hold one sharing session until the user or the desktop closes it.
    async fn share(&self) {
        const PATIENCE: Duration = Duration::from_secs(120);
        let saved = portal::saved_token(&self.host);
        let pending = Portal::connect(&self.host, saved);
        let result = tokio::time::timeout(PATIENCE, pending)
            .await
            .unwrap_or_else(|_| Err(self.host.failed("portal", "timeout", Error::AccessTimeout)));
        let (portal, mut closed) = match result {
            Ok(session) => session,
            Err(error) => {
                self.host
                    .trace(format_args!("portal · access failed · {error}"));
                *lock(&self.grant) = Grant::Failed(error);
                return;
            }
        };
        self.host.trace(format_args!("portal · granted"));
        *lock(&self.grant) = Grant::Given(Arc::new(portal));
        tokio::select! {
            _ = closed.next() => {}
            _ = self.observe() => { closed.next().await; }
        }
        self.host.trace(format_args!("portal · session closed"));
        *lock(&self.active) = Active::new();
        *lock(&self.grant) = Grant::Missing;
    }
}

impl PortalForeground {
    /// Nothing is read, asked or connected yet.
    ///
    /// # Errors
    /// Fails if the system refuses a thread for the desktop services.
    pub fn new(host: Host) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("desktop-portal")
            .enable_all()
            .build()?;
        Ok(Self {
            shared: Arc::new(Shared {
                host,
                grant: Mutex::new(Grant::Missing),
                window: OnceLock::new(),
                active: Mutex::new(Active::new()),
            }),
            runtime: Arc::new(runtime),
        })
    }
}

impl fmt::Debug for PortalForeground {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PortalForeground")
            .field("access", &self.access())
            .finish_non_exhaustive()
    }
}

/// Test hooks for a disposable session.
#[cfg(feature = "fixture")]
#[doc(hidden)]
impl PortalForeground {
    /// Close the sharing session. The portal only announces the end of a
    /// session that it closes itself, so [`ForegroundBackend::access`] does not
    /// change.
    pub fn close_session(&self) -> bool {
        self.shared
            .portal()
            .is_ok_and(|portal| self.runtime.block_on(portal.close()).is_ok())
    }

    /// Forget what has the keyboard. LibreOffice names a container that does
    /// not keep it.
    pub fn lose_focus_event(&self) {
        lock(&self.shared.active).lose_focus();
    }
}

impl ForegroundBackend for PortalForeground {
    fn driver(&self) -> &'static str {
        "xdg-desktop-portal"
    }

    fn platform(&self) -> &'static str {
        if gnome() { "linux-gnome" } else { "linux" }
    }

    // The portal grants both or neither.
    fn access(&self) -> Access {
        let grant = lock(&self.shared.grant);
        let given = matches!(*grant, Grant::Given(_));
        Access {
            screen: given,
            input: given,
            pending: matches!(*grant, Grant::Pending),
            failure: match *grant {
                Grant::Failed(error) => Some(error),
                _ => None,
            },
        }
    }

    fn request_access(&self, _: Capability) {
        if self.shared.window.get().is_none() {
            return;
        }
        let mut grant = lock(&self.shared.grant);
        if matches!(*grant, Grant::Given(_) | Grant::Pending) {
            return;
        }
        *grant = Grant::Pending;
        let shared = self.shared.clone();
        self.runtime.spawn(async move { shared.share().await });
    }

    fn resume_access(&self) {
        if self.shared.window.get().is_none() {
            *lock(&self.shared.grant) = Grant::Failed(Error::HostWindow);
        } else if portal::saved_token(&self.shared.host).is_some() {
            self.request_access(Capability::Screen);
        }
    }

    fn foreground(&self) -> Option<AppId> {
        let window = self.shared.window.get()?;
        window.settle()?;
        self.shared.portal().ok()?;
        let target = window.focus()?;
        (target != window.id).then(|| self.shared.identity(target))
    }

    fn application_name(&self, app: AppId) -> Option<String> {
        (self.foreground() == Some(app)).then(|| self.active_application())?
    }

    fn restore(&self, _: Option<AppId>) {
        // The window manager knows which surface had the keyboard before. A
        // native Wayland surface has no X11 window to activate.
        if self
            .shared
            .window
            .get()
            .and_then(HostWindow::release)
            .is_some()
        {
            self.shared
                .host
                .trace(format_args!("focus · window remapped without activation"));
        }
    }

    fn attach_window(&self, window: RawWindowHandle, background: bool) -> bool {
        let id = match window {
            RawWindowHandle::Xlib(XlibWindowHandle { window, .. }) => u32::try_from(window).ok(),
            RawWindowHandle::Xcb(window) => Some(window.window.get()),
            _ => None,
        };
        let Some(window) = id.and_then(HostWindow::connect) else {
            return false;
        };
        if self.shared.window.set(window).is_err() {
            return false;
        }
        // A toolkit maps the window after its first paint. Keep the previous
        // application active, so the first click needs no handoff.
        if background && let Some(window) = self.shared.window.get() {
            window.open_in_background();
        }
        true
    }

    fn set_passive(&self, passive: bool) {
        if let Some(window) = self.shared.window.get()
            && window.set_passive(passive) == Some(true)
        {
            self.shared
                .host
                .trace(format_args!("focus · passive={passive}"));
        }
    }

    fn take_keyboard(&self) -> bool {
        self.shared
            .window
            .get()
            .and_then(HostWindow::activate)
            .is_some()
    }

    fn has_keyboard(&self) -> Option<bool> {
        let window = self.shared.window.get()?;
        Some(window.focus() == Some(window.id))
    }

    fn tab_held(&self) -> bool {
        const TAB: u32 = 0xff09;
        let window = self.shared.window.get();
        window.and_then(|w| w.key_held(TAB)) == Some(true)
    }

    fn reduced_motion(&self) -> bool {
        // Query the session preference once. Missing schemas or tools use the
        // default cadence, including on minimal X11 desktops.
        static REDUCED: LazyLock<bool> = LazyLock::new(|| {
            std::process::Command::new("gsettings")
                .args(["get", "org.gnome.desktop.interface", "enable-animations"])
                .output()
                .is_ok_and(|output| {
                    output.status.success() && output.stdout.trim_ascii() == b"false"
                })
        });
        *REDUCED
    }

    fn display(&self) -> Option<DisplayArea> {
        display::area(
            self.shared.window.get()?,
            &self.shared.portal().ok()?.monitor,
        )
    }

    fn reader(&self) -> Box<dyn FrameReader> {
        Box::new(video::Frames::new(self.clone()))
    }

    fn labels_at(&self, point: Point) -> Labels {
        self.button_labels(point)
    }

    fn focused_labels(&self) -> Labels {
        self.keyboard_labels()
    }

    fn system_item(&self, point: Point) -> Option<u64> {
        self.shell_button(point)
    }

    fn travel(&self, to: Point) -> Box<dyn Travel> {
        Box::new(input::Jump::new(self.clone(), to))
    }

    fn begin(
        &self,
        gesture: &Gesture,
        _: AppId,
        still_target: &dyn Fn() -> bool,
    ) -> Result<Option<Box<dyn Ongoing>>> {
        self.send(gesture, still_target)
    }
}
