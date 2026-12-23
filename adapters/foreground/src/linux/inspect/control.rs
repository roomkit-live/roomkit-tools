//! Read the name of the control under a gesture.
//!
//! A Wayland application does not know where its window is: it reports the
//! top-left corner of the screen. GNOME Shell knows the place of every window,
//! but not which application owns it. The two are matched by size, and the
//! application is then asked with coordinates relative to its own window.
use atspi_connection::common::{ObjectRef, Role, State};
use futures_util::future::{join, join_all};
use zbus::Connection;

use crate::Labels;

use super::accessible::{
    Bounds, Point, Space, bounds, child_at, contains, controls, name, path_at, role, states, text,
    windows,
};
use super::geometry::{is_row, offset, only_place};

const CONTROLS: [Role; 7] = [
    Role::MenuItem,
    Role::CheckMenuItem,
    Role::RadioMenuItem,
    Role::Button,
    Role::ToggleButton,
    Role::PushButtonMenu,
    Role::Link,
];
const MENU_ITEMS: &[Role] = CONTROLS.split_at(3).0;

/// The application window that has the keyboard, or had it last.
pub(super) enum Owner {
    Active(ObjectRef),
    // GTK 3 deactivates a window while one of its menus is open.
    Previous(ObjectRef),
    Unknown,
}

impl Owner {
    pub(super) fn new(active: Option<&ObjectRef>, previous: Option<&ObjectRef>) -> Self {
        match (active, previous) {
            (Some(window), _) => Self::Active(window.clone()),
            (None, Some(window)) => Self::Previous(window.clone()),
            (None, None) => Self::Unknown,
        }
    }

    fn window(&self) -> Option<&ObjectRef> {
        match self {
            Self::Active(window) | Self::Previous(window) => Some(window),
            Self::Unknown => None,
        }
    }
}

pub(super) struct Scene<'a> {
    pub bus: &'a Connection,
    pub shell: Option<&'a ObjectRef>,
    pub owner: Owner,
    pub point: Point,
    /// Whether the host reviews a control with this label.
    pub reviewed: fn(&str) -> bool,
}

/// The visible windows of the desktop, relative to the shared monitor.
pub(super) enum Windows {
    /// From top to bottom.
    Listed(Vec<Bounds>),
    /// The desktop can list them but did not.
    Silent,
    /// GNOME before version 47 and other desktops.
    Unsupported,
}

/// Where to look inside an application window.
#[derive(Clone, Copy)]
struct Place {
    point: Point,
    space: Space,
}

impl Scene<'_> {
    /// Collect the names of the control. False if it could not be read.
    pub(super) async fn read(&self, windows: Windows, names: &mut Vec<String>) -> bool {
        let stack = match windows {
            Windows::Listed(stack) => stack,
            Windows::Silent => return false,
            Windows::Unsupported => return self.read_as_reported(names).await,
        };
        let Some(top) = stack.iter().position(|&area| contains(area, self.point)) else {
            return true;
        };
        let frame = match self.owner.window() {
            Some(window) => bounds(self.bus, window, Space::Window).await,
            None => None,
        };
        if let Owner::Active(window) = &self.owner
            && let Some(offset) = frame.and_then(|frame| only_place(&stack, top, frame))
        {
            return self.read_at(window, offset, names).await;
        }
        let (found, mut complete) = self.windows_drawn_as(stack[top]).await;
        for (window, offset) in &found {
            complete &= self.read_at(window, *offset, names).await;
        }
        if !found.is_empty() {
            return complete;
        }
        complete && self.read_menu(&stack, top, frame, names).await
    }

    // Without the list of windows, only the application can tell where its
    // window is. A Wayland application cannot.
    async fn read_as_reported(&self, names: &mut Vec<String>) -> bool {
        let window = match &self.owner {
            Owner::Active(window) => window,
            // Only an open menu shows its items. Without a list, the click can
            // be anywhere, for example in an application without names.
            Owner::Previous(window) => {
                let items = self.read_items(window, MENU_ITEMS, None, names).await;
                return items.unwrap_or(true);
            }
            Owner::Unknown => return true,
        };
        let areas = join(
            bounds(self.bus, window, Space::Screen),
            bounds(self.bus, window, Space::Window),
        );
        let (Some(screen), Some(frame)) = areas.await else {
            return false;
        };
        if screen == frame {
            let items = self.read_items(window, &CONTROLS, None, names).await;
            return items.unwrap_or(false);
        }
        let place = Place {
            point: self.point,
            space: Space::Screen,
        };
        let path = path_at(self.bus, window, place.point, place.space).await;
        self.name(window, &path, place, names).await
    }

    // Two maximized windows have the same size. Reading both can only ask
    // for a review that was not needed.
    async fn windows_drawn_as(&self, shown: Bounds) -> (Vec<(ObjectRef, Point)>, bool) {
        let (windows, complete) = windows(self.bus).await;
        let found = windows
            .into_iter()
            .filter(|(window, _)| self.shell.is_none_or(|shell| shell.name != window.name))
            .filter_map(|(window, frame)| Some((window, offset(shown, frame)?)))
            .collect();
        (found, complete)
    }

    // The menus of a menu bar and those of GTK 4 are drawn as windows, but
    // accessibility shows them inside the window that opened them.
    async fn read_menu(
        &self,
        stack: &[Bounds],
        top: usize,
        frame: Option<Bounds>,
        names: &mut Vec<String>,
    ) -> bool {
        let Some(window) = self.owner.window() else {
            return true;
        };
        let Some(frame) = frame else {
            return true; // the window is gone
        };
        let mut places = stack.iter().enumerate();
        let opener = places.find_map(|(i, &area)| Some((i, offset(area, frame)?)));
        if let Some((_, offset)) = opener {
            let place = self.place(offset);
            let path = path_at(self.bus, window, place.point, place.space).await;
            if self.draws(&path, stack[top], offset).await {
                return self.name(window, &path, place, names).await;
            }
        }
        // An X11 application that ignores the scale of the monitor reports
        // another size than the shell. Its window can then be anywhere.
        let active = matches!(self.owner, Owner::Active(_));
        let (kinds, menu) = match opener {
            None if active => (&CONTROLS[..], None),
            _ => (MENU_ITEMS, Some(stack[top])),
        };
        if let Some(complete) = self.read_items(window, kinds, menu, names).await {
            return complete;
        }
        !active || opener.is_some_and(|(place, _)| place < top)
    }

    // GTK 3 places the items of an open menu relative to that menu. Only the
    // controls that the host reviews matter. None if they cannot be listed.
    async fn read_items(
        &self,
        window: &ObjectRef,
        kinds: &[Role],
        menu: Option<Bounds>,
        names: &mut Vec<String>,
    ) -> Option<bool> {
        const LIMIT: i32 = 128;
        let items = controls(self.bus, window, kinds, LIMIT).await?;
        let labels = join_all(items.iter().map(|item| name(self.bus, item))).await;
        let mut complete = items.len() < LIMIT as usize;
        for (item, label) in items.iter().zip(labels) {
            let Some(label) = label else {
                complete = false;
                continue;
            };
            if !(self.reviewed)(&label) {
                continue;
            }
            match bounds(self.bus, item, Space::Window).await.zip(menu) {
                Some((area, menu)) if is_row(area, menu) => {
                    let point = (self.point.0 - menu.0, self.point.1 - menu.1);
                    names.extend(contains(area, point).then_some(label));
                }
                _ => complete = false,
            }
        }
        Some(complete)
    }

    fn place(&self, offset: Point) -> Place {
        let x = self.point.0.saturating_add(offset.0);
        let y = self.point.1.saturating_add(offset.1);
        Place {
            point: (x, y),
            space: Space::Window,
        }
    }

    async fn read_at(&self, window: &ObjectRef, offset: Point, names: &mut Vec<String>) -> bool {
        let place = self.place(offset);
        let path = path_at(self.bus, window, place.point, place.space).await;
        self.name(window, &path, place, names).await
    }

    // Whether one of the objects is the content of the window shown there.
    async fn draws(&self, path: &[ObjectRef], shown: Bounds, expected: Point) -> bool {
        const TOLERANCE: u32 = 16;
        let areas = path.iter().map(|o| bounds(self.bus, o, Space::Window));
        join_all(areas).await.into_iter().flatten().any(|area| {
            offset(shown, area).is_some_and(|found| {
                found.0.abs_diff(expected.0) <= TOLERANCE
                    && found.1.abs_diff(expected.1) <= TOLERANCE
            })
        })
    }

    // Several toolkits report an inner label or image instead of the button,
    // so go up to the control. Its containers say nothing about its effect.
    // False if one of them cannot be read.
    async fn name(
        &self,
        window: &ObjectRef,
        path: &[ObjectRef],
        place: Place,
        names: &mut Vec<String>,
    ) -> bool {
        let known = path
            .iter()
            .map(|node| join(name(self.bus, node), role(self.bus, node)));
        let known = join_all(known).await;
        let title = self.menu_title(path, &known, place).await;
        for (node, (label, role)) in path.iter().zip(known).skip(title.unwrap_or(0)) {
            let Some(label) = displayed(self.bus, window, node, label, role).await else {
                return false;
            };
            let found = (self.reviewed)(&label) || role.is_some_and(|r| CONTROLS.contains(&r));
            names.extend((!label.is_empty()).then_some(label));
            if found {
                break;
            }
        }
        true
    }

    // GTK 3 places the items of an open menu relative to that menu, so a point
    // on its title can also fall on one of them. The title is then the target.
    async fn menu_title(
        &self,
        path: &[ObjectRef],
        known: &[(Option<String>, Option<Role>)],
        place: Place,
    ) -> Option<usize> {
        let title = known.windows(2).rposition(|pair| {
            pair[0].1 == Some(Role::Menu) && matches!(pair[1].1, Some(Role::Menu | Role::MenuBar))
        })?;
        let area = bounds(self.bus, &path[title], place.space).await?;
        contains(area, place.point).then_some(title)
    }
}

/// Collect the names of the objects that have the keyboard, and whether one of
/// them hides its text. False if one of them has a name that cannot be read.
/// None if the active window must be searched: an event can be late, and the
/// last one of LibreOffice names a container that does not keep the keyboard. A
/// silent window was searched already.
pub(super) async fn read_focused(
    bus: &Connection,
    owner: &Owner,
    focused: &[ObjectRef],
    silent: bool,
    found: &mut Labels,
) -> Option<bool> {
    if let Owner::Active(window) = owner
        && !silent
    {
        let node = focused.iter().find(|node| node.name == window.name)?;
        if !states(bus, node).await?.contains(State::Focused) {
            return None;
        }
    }
    let mut complete = true;
    for node in focused {
        let (label, role) = join(name(bus, node), role(bus, node)).await;
        let window = owner.window();
        // An application that has closed leaves its last object behind.
        if label.is_none() && window.is_none_or(|window| window.name != node.name) {
            continue;
        }
        found.secure |= role == Some(Role::PasswordText);
        match displayed(bus, window.unwrap_or(node), node, label, role).await {
            Some(label) => found.names.extend((!label.is_empty()).then_some(label)),
            None => complete = false,
        }
    }
    Some(complete)
}

// The name of an object, or the text that it shows if it has none. None if the
// object is gone, or if it is a menu item without any readable label.
async fn displayed(
    bus: &Connection,
    window: &ObjectRef,
    node: &ObjectRef,
    label: Option<String>,
    role: Option<Role>,
) -> Option<String> {
    let label = label?;
    if !label.is_empty() {
        return Some(label);
    }
    match role? {
        Role::Invalid => Some(text(bus, node).await.unwrap_or_default()),
        Role::MenuItem => text_in_row(bus, window, node).await,
        _ => Some(label),
    }
}

// GTK 4 gives no name to a menu item and does not list its label either. The
// label is found by its position, after a possible check mark.
async fn text_in_row(bus: &Connection, window: &ObjectRef, row: &ObjectRef) -> Option<String> {
    let (x, y, w, h) = bounds(bus, row, Space::Window).await?;
    for part in [8, 4, 2] {
        let place = (x.saturating_add(w / part), y.saturating_add(h / 2));
        if let Some(node) = child_at(bus, window, place, Space::Window).await
            && let Some(label) = text(bus, &node).await.filter(|s| !s.is_empty())
        {
            return Some(label);
        }
    }
    None
}
