//! What only GNOME Shell knows: its own panel buttons and where each window is.
use atspi_connection::common::{ObjectRef, Role, State};
use futures_util::future::join_all;
use std::hash::{DefaultHasher, Hash, Hasher};
use zbus::{Connection, fdo::DBusProxy};

use super::accessible::{
    self, ACCESSIBLE, Bounds, Point, Space, applications, bounds, child_at, children, contains,
    controls, name, proxy, role, states,
};
use super::control::Windows;
use crate::{DesktopWindow, linux::portal::Monitor};

pub(super) struct Item {
    pub identity: u64,
    pub label: String,
}

#[derive(Clone)]
pub(super) struct Shell {
    pub stage: ObjectRef,
    // Containers of the application windows, from bottom to top.
    layers: Option<[ObjectRef; 2]>,
}

impl Shell {
    pub(super) async fn find(bus: &Connection, process: u32) -> Option<Self> {
        let stage = stage(bus, process).await?;
        let layers = layers(bus, &stage).await?;
        Some(Self { stage, layers })
    }

    pub(super) fn knows_windows(&self) -> bool {
        self.layers.is_some()
    }

    /// The application windows, from top to bottom and without the host's own.
    /// The bounds are relative to the shared monitor and include the invisible
    /// shadow that some applications draw.
    pub(super) async fn windows(
        &self,
        bus: &Connection,
        monitor: &Monitor,
        own: &[DesktopWindow],
    ) -> Windows {
        match &self.layers {
            Some(layers) => self
                .list(bus, layers, monitor, own)
                .await
                .map_or(Windows::Silent, Windows::Listed),
            None => Windows::Unsupported,
        }
    }

    // One window without an answer could be the one under the gesture.
    async fn list(
        &self,
        bus: &Connection,
        layers: &[ObjectRef],
        monitor: &Monitor,
        own: &[DesktopWindow],
    ) -> Option<Vec<Bounds>> {
        let (left, top) = match monitor.position {
            Some(position) => position,
            None => self.only_monitor(bus, monitor).await?,
        };
        let mut found = Vec::new();
        for layer in layers.iter().rev() {
            let windows = children(bus, layer).await?;
            let shown = join_all(windows.iter().rev().map(|w| visible_window(bus, w))).await;
            let shown: Vec<Option<Bounds>> = shown.into_iter().collect::<Option<_>>()?;
            found.extend(
                shown
                    .into_iter()
                    .flatten()
                    .map(|(x, y, w, h)| (x.saturating_sub(left), y.saturating_sub(top), w, h))
                    .filter(|&area| !is_own(area, own)),
            );
        }
        Some(found)
    }

    // The position is only unnecessary when there is a single monitor.
    async fn only_monitor(&self, bus: &Connection, monitor: &Monitor) -> Option<Point> {
        let desktop = bounds(bus, &self.stage, Space::Screen).await?;
        let (w, h) = (monitor.size.0 as i32, monitor.size.1 as i32);
        (desktop == (0, 0, w, h)).then_some((0, 0))
    }

    pub(super) async fn item(
        &self,
        bus: &Connection,
        (x, y): (u32, u32),
        size: (u32, u32),
    ) -> Option<Item> {
        let point = (x as i32, y as i32);
        let desktop = child_at(bus, &self.stage, point, Space::Screen).await?;
        let (w, h) = (size.0 as i32, size.1 as i32);
        if bounds(bus, &desktop, Space::Screen).await? != (0, 0, w, h) {
            return None;
        }
        let panel = child_at(bus, &desktop, point, Space::Screen).await?;
        let rect = bounds(bus, &panel, Space::Screen).await?;
        if !edge_panel(rect, (w, h)) || !contains(rect, point) {
            return None;
        }
        if role(bus, &panel).await? != Role::Panel {
            return None;
        }
        button_at(bus, &panel, point).await
    }
}

/// The process of GNOME Shell on the session bus. None on another desktop.
pub(super) async fn process(session: &Connection) -> Option<u32> {
    DBusProxy::new(session)
        .await
        .ok()?
        .get_connection_unix_process_id("org.gnome.Shell".try_into().ok()?)
        .await
        .ok()
}

// Match the shell across the session and accessibility buses by process,
// never by an application's self-reported display name.
async fn stage(bus: &Connection, process: u32) -> Option<ObjectRef> {
    for app in applications(bus).await? {
        if accessible::process(bus, &app).await == Some(process) {
            let root = proxy(bus, &app, ACCESSIBLE).await?;
            let stage: ObjectRef = root.call("GetChildAtIndex", &0i32).await.ok()?;
            return (stage.name == app.name).then_some(stage);
        }
    }
    None
}

// Mutter names its two window containers. The second one holds X11 menus and
// tooltips. The names are not translated. The outer None is a missing answer,
// the inner one a version of GNOME without these names.
async fn layers(bus: &Connection, stage: &ObjectRef) -> Option<Option<[ObjectRef; 2]>> {
    let parts = children(bus, stage).await?;
    let nodes = join_all(parts.iter().map(|part| children(bus, part))).await;
    let nodes: Vec<ObjectRef> = nodes.into_iter().flatten().flatten().collect();
    let names = join_all(nodes.iter().map(|node| name(bus, node))).await;
    let names: Vec<String> = names.into_iter().collect::<Option<_>>()?;
    let find = |label: &str| {
        let place = names.iter().position(|name| name == label)?;
        Some(nodes[place].clone())
    };
    Some(
        find("Window group")
            .zip(find("Top window group"))
            .map(Into::into),
    )
}

// The outer None is a missing answer, the inner one an object that is not a
// visible window: the wallpaper has no name, a minimized window is not showing.
async fn visible_window(bus: &Connection, node: &ObjectRef) -> Option<Option<Bounds>> {
    let states = states(bus, node).await?;
    if !states.contains(State::Showing) || name(bus, node).await?.is_empty() {
        return Some(None);
    }
    bounds(bus, node, Space::Screen).await.map(Some)
}

// The host's windows are known from X11, rounded outwards.
fn is_own((x, y, w, h): Bounds, own: &[DesktopWindow]) -> bool {
    let near = |a: i32, b: u32| a.abs_diff(b as i32) <= 2;
    let (right, bottom) = (x.saturating_add(w), y.saturating_add(h));
    own.iter().any(|o| {
        near(x, o.left) && near(y, o.top) && near(right, o.right) && near(bottom, o.bottom)
    })
}

// GNOME can hit the transparent dock background instead of its sibling
// containing the buttons. Ask only that panel for its enabled, visible buttons.
async fn button_at(bus: &Connection, panel: &ObjectRef, point: Point) -> Option<Item> {
    const LIMIT: i32 = 64;
    let buttons = controls(bus, panel, &[Role::Button], LIMIT).await?;
    if buttons.len() >= LIMIT as usize {
        return None;
    }
    let mut found = None;
    for item in buttons {
        if item.name != panel.name {
            return None;
        }
        let rect = bounds(bus, &item, Space::Screen).await?;
        if !contains(rect, point) {
            continue;
        }
        if found.is_some() {
            return None;
        }
        let label = name(bus, &item).await?;
        if label.trim().is_empty() {
            return None;
        }
        let mut hash = DefaultHasher::new();
        (panel, item, rect, &label).hash(&mut hash);
        found = Some(Item {
            identity: hash.finish(),
            label,
        });
    }
    found
}

// Exclude full-screen containers (e.g. the overview) and off-screen actors.
// AT-SPI may use i32::MIN for every coordinate of an invisible object.
fn edge_panel((x, y, width, height): Bounds, (w, h): (i32, i32)) -> bool {
    if !(1..=w).contains(&width)
        || !(1..=h).contains(&height)
        || !(0..=w - width).contains(&x)
        || !(0..=h - height).contains(&y)
    {
        return false;
    }
    let vertical = (x == 0 || x == w - width) && width < height && width < w / 2;
    let horizontal = (y == 0 || y == h - height) && height < width && height < h / 2;
    vertical || horizontal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_visible_edge_panels_can_supply_system_items() {
        let size = (1920, 1080);
        assert!(edge_panel((0, 32, 67, 1048), size));
        assert!(edge_panel((1853, 32, 67, 1048), size));
        assert!(edge_panel((0, 0, 1920, 32), size));
        assert!(edge_panel((400, 1016, 1120, 64), size));
        assert!(!edge_panel((0, 0, 1920, 1080), size));
        assert!(!edge_panel((200, 100, 70, 800), size));
        assert!(!edge_panel((-65, 32, 67, 1048), size));
        assert!(!edge_panel((0, 32, i32::MIN, i32::MIN), size));
    }
}
