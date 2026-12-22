//! The host's own window, as X11 and the window manager see it.
//!
//! Return focus to the previous surface using the window manager's own stack.
//! In particular, a native Wayland surface has no X11 window ID to activate.
use super::lock;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    properties::WmHints,
    protocol::xproto::{
        AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt, EventMask,
        GetKeyboardMappingReply, MapState, PropMode,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

x11rb::atom_manager! {
    Atoms: AtomCookies {
        _NET_ACTIVE_WINDOW,
        _NET_WM_STATE,
        _NET_WM_STATE_ABOVE,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DOCK,
        _NET_WM_WINDOW_TYPE_NORMAL,
    }
}

pub(super) struct HostWindow {
    pub connection: RustConnection,
    pub id: u32,
    pub root: u32,
    atoms: Atoms,
    handoff: Mutex<Option<Handoff>>,
    // Whether it is a panel now. None where a panel would not help.
    passive: Option<Mutex<bool>>,
}

struct Handoff {
    started: Instant,
    hints: WmHints,
}

// Who asks, in requests to the window manager.
const APPLICATION: u32 = 1;

impl HostWindow {
    pub fn connect(id: u32) -> Option<Self> {
        let (connection, screen) = x11rb::connect(None).ok()?;
        let root = connection.setup().roots.get(screen)?.root;
        let atoms = Atoms::new(&connection).ok()?.reply().ok()?;
        Some(Self {
            connection,
            id,
            root,
            atoms,
            handoff: Mutex::new(None),
            passive: super::gnome().then(|| Mutex::new(false)),
        })
    }

    /// Let the window open without taking the keyboard, where it can later
    /// receive clicks without taking it either.
    pub fn open_in_background(&self) -> Option<()> {
        self.passive.as_ref()?;
        self.decline_activation()
    }

    // A normal XWayland window with WM_HINTS.input=false can still take
    // keyboard focus away from Wayland clients on click. GNOME delivers
    // clicks to a dock without changing the active window.
    /// Whether something changed. None if it cannot.
    pub fn set_passive(&self, enabled: bool) -> Option<bool> {
        let mut passive = lock(self.passive.as_ref()?);
        if *passive == enabled {
            return Some(false);
        }
        // The WM can constrain a normal window to the work area. Keep its
        // visible origin when the panel becomes exempt from that constraint.
        if enabled {
            self.keep_origin()?;
        }
        let kind = if enabled {
            self.atoms._NET_WM_WINDOW_TYPE_DOCK
        } else {
            self.atoms._NET_WM_WINDOW_TYPE_NORMAL
        };
        self.connection
            .change_property32(
                PropMode::REPLACE,
                self.id,
                self.atoms._NET_WM_WINDOW_TYPE,
                AtomEnum::ATOM,
                &[kind],
            )
            .ok()?
            .check()
            .ok()?;
        *passive = enabled;
        Some(true)
    }

    fn keep_origin(&self) -> Option<()> {
        let pos = self
            .connection
            .translate_coordinates(self.id, self.root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        let bounds = ConfigureWindowAux::new()
            .x(i32::from(pos.dst_x))
            .y(i32::from(pos.dst_y));
        self.connection
            .configure_window(self.id, &bounds)
            .ok()?
            .check()
            .ok()
    }

    pub fn focus(&self) -> Option<u32> {
        Some(self.connection.get_input_focus().ok()?.reply().ok()?.focus)
    }

    fn decline_activation(&self) -> Option<()> {
        let mut pending = lock(&self.handoff);
        if pending.is_some() {
            return None;
        }
        // A zero _NET_WM_USER_TIME makes GNOME treat this as a denied
        // activation and announce that the window is ready. Explicitly decline
        // focus on this map, preserving the other window manager hints.
        let x = &self.connection;
        let hints = WmHints::get(x, self.id)
            .ok()?
            .reply()
            .ok()?
            .unwrap_or_default();
        WmHints {
            input: Some(false),
            ..hints
        }
        .set(x, self.id)
        .ok()?
        .check()
        .ok()?;
        *pending = Some(Handoff {
            started: Instant::now(),
            hints,
        });
        Some(())
    }

    pub fn release(&self) -> Option<()> {
        if self.focus()? != self.id {
            return None;
        }
        self.decline_activation()?;
        let x = &self.connection;
        x.unmap_window(self.id).ok()?.check().ok()?;
        x.map_window(self.id).ok()?.check().ok()?;
        self.restore_level()
    }

    // Withdrawing the window clears its always-on-top state. Request the
    // original level without activating the window.
    fn restore_level(&self) -> Option<()> {
        const ADD: u32 = 1;
        self.ask_window_manager(
            self.atoms._NET_WM_STATE,
            [ADD, self.atoms._NET_WM_STATE_ABOVE, 0, APPLICATION, 0],
        )
    }

    // Winit does not notice that the window lost the focus when it was
    // remapped, so it drops its own request. A prompt would show its keys while
    // they still go to the application underneath.
    pub fn activate(&self) -> Option<()> {
        self.ask_window_manager(
            self.atoms._NET_ACTIVE_WINDOW,
            [APPLICATION, x11rb::CURRENT_TIME, 0, 0, 0],
        )
    }

    fn ask_window_manager(&self, request: u32, data: [u32; 5]) -> Option<()> {
        let event = ClientMessageEvent::new(32, self.id, request, data);
        self.connection
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )
            .ok()?
            .check()
            .ok()
    }

    pub fn settle(&self) -> Option<()> {
        let mut pending = lock(&self.handoff);
        let Some(handoff) = pending.as_ref() else {
            return Some(());
        };
        // MapWindow is asynchronous. Avoid the WM's transient focus window
        // and wait for the window to be visible before enabling typing again.
        if handoff.started.elapsed() < Duration::from_millis(120) {
            return None;
        }
        let x = &self.connection;
        let attributes = x.get_window_attributes(self.id).ok()?.reply().ok()?;
        if attributes.map_state != MapState::VIEWABLE {
            return None;
        }
        let mut hints = handoff.hints;
        hints.input.get_or_insert(true);
        hints.set(x, self.id).ok()?.check().ok()?;
        *pending = None;
        Some(())
    }
}

fn keyboard(x: &RustConnection) -> Option<GetKeyboardMappingReply> {
    let keys = x.setup();
    let count = keys
        .max_keycode
        .checked_sub(keys.min_keycode)?
        .checked_add(1)?;
    x.get_keyboard_mapping(keys.min_keycode, count)
        .ok()?
        .reply()
        .ok()
}

impl HostWindow {
    /// Whether X11 sees this key down. XWayland only knows the keyboard while
    /// one of its windows has the focus.
    pub fn key_held(&self, symbol: u32) -> Option<bool> {
        let x = &self.connection;
        let map = keyboard(x)?;
        let down = x.query_keymap().ok()?.reply().ok()?.keys;
        let width = usize::from(map.keysyms_per_keycode).max(1);
        Some(
            map.keysyms
                .chunks(width)
                .zip(usize::from(x.setup().min_keycode)..)
                .any(|(symbols, code)| {
                    symbols.contains(&symbol) && down[code / 8] & (1 << (code % 8)) != 0
                }),
        )
    }

    /// Whether the active layout has a key for each of these symbols.
    pub fn supports(&self, symbols: &[i32]) -> Option<bool> {
        let map = keyboard(&self.connection)?;
        Some(
            symbols
                .iter()
                .all(|&key| map.keysyms.contains(&(key as u32))),
        )
    }
}
