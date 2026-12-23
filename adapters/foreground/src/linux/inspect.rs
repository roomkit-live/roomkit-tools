//! XWayland can report the same X focus window for two native apps.
//! Track accessible window identities as well, without enabling a screen
//! reader. Read only the bounds of the windows and the proposed control.
mod accessible;
mod active;
mod control;
mod geometry;
mod shell;

use super::{PortalForeground, Shared, lock};
use crate::Labels;
pub(super) use active::Active;
use active::Desktop;
use atspi_connection::{
    AccessibilityConnection,
    common::{
        ObjectRef, State,
        events::{
            Event, ObjectEvents, WindowEvents,
            focus::FocusEvent,
            window::{ActivateEvent, DeactivateEvent},
        },
    },
};
use control::{Owner, Scene, Windows};
use futures_util::StreamExt;
use shell::Shell;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    time::Duration,
};
use tokio::time::error::Elapsed;
use zbus::{Connection, MatchRule, fdo::DBusProxy, message::Type};

// Time for an application to describe the control under a gesture.
const ANSWER: Duration = Duration::from_millis(55);

impl Shared {
    pub(super) async fn observe(&self) -> Option<()> {
        let bus = AccessibilityConnection::new().await.ok()?;
        bus.register_event::<ActivateEvent>().await.ok()?;
        bus.register_event::<DeactivateEvent>().await.ok()?;
        bus.register_event::<FocusEvent>().await.ok()?;
        register_focus(&bus).await?;
        // The connection delivers no answer while its event queue is full, so ask
        // for the desktop and empty the queue at the same time.
        let connection = bus.connection();
        lock(&self.active).searching_window = true;
        let search = async {
            self.find_active(connection).await;
            lock(&self.active).searching_window = false;
        };
        tokio::join!(self.find_desktop(connection), search, self.follow(&bus)).2
    }

    // No event tells which window was already active before this listened. An
    // application that does not answer can own it, so ask again until it does or
    // until another window becomes active.
    async fn find_active(&self, bus: &Connection) {
        while lock(&self.active).searching_window {
            let (windows, complete) = accessible::active_windows(bus).await;
            if self.adopt_active(bus, windows).await.is_some() || complete {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    async fn adopt_active(&self, bus: &Connection, windows: Vec<ObjectRef>) -> Option<()> {
        let desktop = shell::process(self.portal().ok()?.remote.connection()).await;
        for window in windows {
            let shell = desktop.is_some() && accessible::process(bus, &window).await == desktop;
            if shell || !is_application(bus, &window).await {
                continue;
            }
            let mut active = lock(&self.active);
            if active.window.is_none() && active.previous.is_none() {
                self.host
                    .trace(format_args!("accessibility · active window found"));
                active.activate(window);
            }
            return Some(());
        }
        None
    }

    async fn follow(&self, bus: &AccessibilityConnection) -> Option<()> {
        let stream = bus.event_stream();
        futures_util::pin_mut!(stream);
        while let Some(message) = stream.next().await {
            let Some(change) = message.ok().and_then(Change::read) else {
                continue;
            };
            if let Change::Activated(node) | Change::Focused(node, true) = &change
                && !is_application(bus.connection(), node).await
            {
                continue;
            }
            let mut active = lock(&self.active);
            match change {
                Change::Activated(window) => active.activate(window),
                Change::Deactivated(window) => active.deactivate(&window),
                Change::Focused(node, gained) => active.focus(node, gained),
            }
        }
        None
    }

    async fn find_desktop(&self, bus: &Connection) -> Option<()> {
        let portal = self.portal().ok()?;
        let process = shell::process(portal.remote.connection()).await;
        {
            let mut active = lock(&self.active);
            active.connection = Some(bus.clone());
            active.desktop = process.map_or(Desktop::Other, |_| Desktop::Searching);
        }
        let process = process?;
        loop {
            let search = tokio::time::timeout(Duration::from_secs(5), Shell::find(bus, process));
            let found = search.await.ok().flatten();
            self.host.trace(format_args!(
                "accessibility · gnome_shell={} windows={}",
                found.is_some(),
                found.as_ref().is_some_and(Shell::knows_windows)
            ));
            if let Some(shell) = found {
                lock(&self.active).desktop = Desktop::Gnome(shell);
                return Some(());
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    // The host uses this opaque identity for equality only. Keep it negative to
    // avoid a collision with its real process ID.
    pub(super) fn identity(&self, xid: u32) -> i32 {
        let mut hash = DefaultHasher::new();
        xid.hash(&mut hash);
        lock(&self.active).window.hash(&mut hash);
        (hash.finish() as i32) | i32::MIN
    }
}

// GTK, Qt and the browsers no longer send the older focus event. Only ask for
// this one of the many states, which can change at any time.
async fn register_focus(bus: &AccessibilityConnection) -> Option<()> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface("org.a11y.atspi.Event.Object")
        .ok()?
        .member("StateChanged")
        .ok()?
        .arg(0, "focused")
        .ok()?
        .build();
    let registry = &**bus;
    registry
        .register_event("object:state-changed:focused")
        .await
        .ok()?;
    let messages = DBusProxy::new(bus.connection()).await.ok()?;
    messages.add_match_rule(rule).await.ok()
}

enum Change {
    Activated(ObjectRef),
    Deactivated(ObjectRef),
    /// True when the object gets the keyboard, false when it loses it.
    Focused(ObjectRef, bool),
}

impl Change {
    fn read(event: Event) -> Option<Self> {
        Some(match event {
            Event::Window(WindowEvents::Activate(event)) => Self::Activated(event.item),
            Event::Window(WindowEvents::Deactivate(event)) => Self::Deactivated(event.item),
            Event::Object(ObjectEvents::StateChanged(event)) if event.state == State::Focused => {
                Self::Focused(event.item, event.enabled)
            }
            other => Self::Focused(FocusEvent::try_from(other).ok()?.item, true),
        })
    }
}

// Neither the host nor the process that draws the title bars of X11 windows for
// Mutter can own the control under a gesture.
async fn is_application(bus: &Connection, window: &ObjectRef) -> bool {
    let read = async {
        futures_util::join!(
            accessible::process(bus, window),
            accessible::application_name(bus, window)
        )
    };
    let Ok((process, name)) = tokio::time::timeout(ANSWER, read).await else {
        return true;
    };
    process != Some(std::process::id()) && name.as_deref() != Some("mutter-x11-frames")
}

impl PortalForeground {
    // `Err` means that the shell did not answer in time.
    fn shell_item(&self, point: (u32, u32)) -> Result<Option<shell::Item>, Elapsed> {
        let known = {
            let active = lock(&self.shared.active);
            let connection = active.connection.clone();
            connection.zip(active.desktop.shell().cloned())
        };
        let known = known.zip(self.shared.portal().ok());
        let Some(((bus, shell), portal)) = known else {
            return Ok(None);
        };
        let size = portal.monitor.size;
        self.runtime
            .block_on(async { tokio::time::timeout(ANSWER, shell.item(&bus, point, size)).await })
    }

    /// A button of GNOME Shell. Silence identifies nothing.
    pub(super) fn shell_button(&self, point: (u32, u32)) -> Option<u64> {
        Some(self.shell_item(point).ok()??.identity)
    }

    /// The name that the application of the active window gives itself.
    pub(super) fn active_application(&self) -> Option<String> {
        let (bus, window) = {
            let active = lock(&self.shared.active);
            let window = active.window.as_ref().or(active.previous.as_ref());
            (active.connection.clone()?, window?.clone())
        };
        let read = accessible::application_name(&bus, &window);
        self.runtime
            .block_on(async { tokio::time::timeout(ANSWER, read).await })
            .ok()?
            .filter(|name| !name.trim().is_empty())
    }

    pub(super) fn button_labels(&self, point: (u32, u32)) -> Labels {
        let mut labels = self
            .control_labels(point)
            .unwrap_or_else(|| Labels::known(Vec::new()));
        match self.shell_item(point) {
            Ok(item) => labels.names.extend(item.map(|item| item.label)),
            Err(_) => labels.answered = false,
        }
        labels
    }

    pub(super) fn keyboard_labels(&self) -> Labels {
        let mut found = Labels::unanswered();
        let (bus, owner, focused, silent) = {
            let active = lock(&self.shared.active);
            if active.searching_window || active.searching_focus {
                return Labels::unanswered();
            }
            let Some(bus) = active.connection.clone() else {
                return Labels::known(Vec::new());
            };
            let owner = Owner::new(active.window.as_ref(), active.previous.as_ref());
            (bus, owner, active.focused.clone(), active.silent)
        };
        let read = control::read_focused(&bus, &owner, &focused, silent, &mut found);
        let read = self
            .runtime
            .block_on(async { tokio::time::timeout(ANSWER, read).await });
        if let (Ok(None), Owner::Active(window)) = (&read, owner) {
            self.search_focus(bus, window, focused);
        }
        found.answered = matches!(read, Ok(Some(true)));
        found
    }

    // A large window takes longer than an answer. The next read uses the result.
    fn search_focus(&self, bus: Connection, window: ObjectRef, known: Vec<ObjectRef>) {
        const LIMIT: Duration = Duration::from_secs(2);
        lock(&self.shared.active).searching_focus = true;
        let shared = self.shared.clone();
        self.runtime.spawn(async move {
            let search = accessible::focused_in(&bus, &window);
            let (found, complete) = tokio::time::timeout(LIMIT, search)
                .await
                .unwrap_or_default();
            let mut active = lock(&shared.active);
            active.searching_focus = false;
            // An event that came in the meantime knows better.
            if active.window == Some(window) && active.focused == known {
                active.searched(found, complete);
            }
        });
    }

    fn control_labels(&self, (x, y): (u32, u32)) -> Option<Labels> {
        let shared = &self.shared;
        let monitor = shared.portal().ok()?.monitor;
        let (bus, desktop, owner) = {
            let state = lock(&shared.active);
            let owner = Owner::new(state.window.as_ref(), state.previous.as_ref());
            (state.connection.clone()?, state.desktop.clone(), owner)
        };
        if matches!(desktop, Desktop::Searching) {
            return Some(Labels::unanswered());
        }
        let own = shared.own_surfaces(&monitor);
        let point = (x as i32, y as i32);
        let mut names = Vec::new();
        let read = async {
            let shell = desktop.shell();
            let windows = match shell {
                Some(shell) => shell.windows(&bus, &monitor, &own).await,
                None => Windows::Unsupported,
            };
            let scene = Scene {
                bus: &bus,
                shell: shell.map(|shell| &shell.stage),
                owner,
                point,
                reviewed: shared.host.reviewed,
            };
            scene.read(windows, &mut names).await
        };
        let answered = self
            .runtime
            .block_on(async { tokio::time::timeout(ANSWER, read).await })
            .unwrap_or(false);
        Some(Labels {
            answered,
            ..Labels::known(names)
        })
    }
}
