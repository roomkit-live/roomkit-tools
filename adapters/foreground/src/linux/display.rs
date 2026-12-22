//! Where the shared monitor is on the X11 desktop that holds the host's windows.
//! The portal counts in the compositor's logical units. X11 uses the same
//! layout, multiplied by a single scale.
use super::{Shared, focus::HostWindow, portal::Monitor};
use crate::{DesktopWindow, DisplayArea};
use x11rb::{
    connection::Connection as _,
    protocol::{
        randr::ConnectionExt as _,
        xproto::{ConnectionExt as _, MapState, WindowClass},
    },
};

/// X11 bounds in pixels: left, top, width and height.
type Bounds = (f64, f64, f64, f64);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    left: f64,
    top: f64,
    scale: f64,
}

impl Placement {
    // Two monitors can have the same size. Without a position that matches a
    // single one, report nothing instead of guessing.
    fn find(monitors: &[Bounds], shared: &Monitor) -> Option<Self> {
        let (w, h) = (f64::from(shared.size.0), f64::from(shared.size.1));
        let mut candidates = monitors.iter().filter_map(|&(left, top, width, height)| {
            let scale = width / w;
            let near = |a: f64, b: f64| (a - b).abs() <= 2. * scale.max(1.);
            let placed = monitors.len() == 1
                || shared.position.is_none_or(|(x, y)| {
                    near(left, f64::from(x) * scale) && near(top, f64::from(y) * scale)
                });
            (scale > 0. && near(height, h * scale) && placed).then_some(Self { left, top, scale })
        });
        let found = candidates.next()?;
        candidates.next().is_none().then_some(found)
    }

    // Round outwards. A partly covered pixel belongs to the surface above it.
    fn window(self, id: u32, (x, y, w, h): Bounds, size: (u32, u32)) -> Option<DesktopWindow> {
        let clip = |value: f64, limit: u32| value.clamp(0., f64::from(limit)) as u32;
        let left = clip(((x - self.left) / self.scale).floor(), size.0);
        let top = clip(((y - self.top) / self.scale).floor(), size.1);
        let right = clip(((x + w - self.left) / self.scale).ceil(), size.0);
        let bottom = clip(((y + h - self.top) / self.scale).ceil(), size.1);
        (left < right && top < bottom).then_some(DesktopWindow {
            owner: std::process::id().cast_signed(),
            id,
            left,
            top,
            right,
            bottom,
        })
    }
}

fn placement(host: &HostWindow, shared: &Monitor) -> Option<Placement> {
    let reply = host
        .connection
        .randr_get_monitors(host.root, true)
        .ok()?
        .reply()
        .ok()?;
    let monitors: Vec<Bounds> = reply
        .monitors
        .iter()
        .map(|m| (m.x.into(), m.y.into(), m.width.into(), m.height.into()))
        .collect();
    Placement::find(&monitors, shared)
}

pub(super) fn area(host: &HostWindow, shared: &Monitor) -> Option<DisplayArea> {
    let Placement { left, top, scale } = placement(host, shared)?;
    Some(DisplayArea {
        left,
        top,
        width: f64::from(shared.size.0) * scale,
        height: f64::from(shared.size.1) * scale,
        scale,
    })
}

impl Shared {
    /// The host's windows on the shared monitor. An empty list is safe: a
    /// review then also compares the pixels that they cover.
    pub(super) fn own_surfaces(&self, shared: &Monitor) -> Vec<DesktopWindow> {
        let host = self.window.get();
        host.and_then(|host| own_surfaces(host, shared))
            .unwrap_or_default()
    }
}

fn own_surfaces(host: &HostWindow, shared: &Monitor) -> Option<Vec<DesktopWindow>> {
    let placement = placement(host, shared)?;
    let x = &host.connection;
    // A window toolkit creates every window from the X client of the first.
    let client = !x.setup().resource_id_mask;
    let children = x.query_tree(host.root).ok()?.reply().ok()?.children;
    let overlays = children
        .into_iter()
        .filter(|&id| id != host.id && (id ^ host.id) & client == 0);
    Some(
        [host.id]
            .into_iter()
            .chain(overlays)
            .filter_map(|id| placement.window(id, visible_bounds(host, id)?, shared.size))
            .collect(),
    )
}

// A window manager can put the window inside its own frame, so ask for the
// position on the desktop. A window can close between two requests.
fn visible_bounds(host: &HostWindow, id: u32) -> Option<Bounds> {
    let x = &host.connection;
    let attributes = x.get_window_attributes(id).ok()?.reply().ok()?;
    if attributes.map_state != MapState::VIEWABLE || attributes.class != WindowClass::INPUT_OUTPUT {
        return None;
    }
    let size = x.get_geometry(id).ok()?.reply().ok()?;
    let origin = x
        .translate_coordinates(id, host.root, 0, 0)
        .ok()?
        .reply()
        .ok()?;
    Some((
        origin.dst_x.into(),
        origin.dst_y.into(),
        size.width.into(),
        size.height.into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(monitors: &[Bounds], position: Option<(i32, i32)>) -> Option<Placement> {
        Placement::find(monitors, &Monitor::test((1920, 1080), position))
    }

    #[test]
    fn the_shared_monitor_can_be_right_of_or_below_another() {
        let first = (0., 0., 1920., 1080.);
        let second = (1920., 0., 1920., 1080.);
        let below = (0., 1080., 1920., 1080.);
        let all = [first, second, below];
        for (left, top, ..) in all {
            assert_eq!(
                placed(&all, Some((left as i32, top as i32))),
                Some(Placement {
                    left,
                    top,
                    scale: 1.
                })
            );
        }
        // Same size and no position, or a monitor X11 does not know.
        assert_eq!(placed(&all, None), None);
        assert_eq!(placed(&all, Some((3840, 0))), None);
        // The only monitor is the shared one, whatever its reported position.
        assert!(placed(&[first], None).is_some());
        assert!(placed(&[first], Some((40, 0))).is_some());
        assert_eq!(placed(&[(0., 0., 1280., 1024.)], None), None);
        assert_eq!(placed(&[], None), None);
    }

    #[test]
    fn xwayland_pixels_are_converted_to_screenshot_pixels() {
        // Both monitors at 200% with native XWayland scaling.
        let monitors = [(0., 0., 2880., 1800.), (2880., 0., 3840., 2160.)];
        let place = placed(&monitors, Some((1440, 0))).unwrap();
        assert_eq!(
            place,
            Placement {
                left: 2880.,
                top: 0.,
                scale: 2.
            }
        );
        let window = |bounds| {
            place
                .window(7, bounds, (1920, 1080))
                .map(|w| (w.left, w.top, w.right, w.bottom))
        };
        assert_eq!(
            window((3081., 101., 200., 60.)),
            Some((100, 50, 201, 81)),
            "a partly covered pixel is part of the window"
        );
        assert_eq!(
            window((2780., -20., 200., 60.)),
            Some((0, 0, 50, 20)),
            "only the part on the shared monitor counts"
        );
        assert_eq!(window((100., 100., 200., 60.)), None);
    }
}
