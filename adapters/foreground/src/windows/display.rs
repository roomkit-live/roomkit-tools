//! The controlled monitor in physical pixels and in screenshot pixels: the
//! primary one, or the one that shows the foreground window.
//!
//! A per-monitor DPI-aware process sees physical coordinates everywhere. The
//! screenshot is scaled to logical pixels so that models see the same layout
//! at every display scale.
use super::Shared;
use crate::{DesktopWindow, DisplayArea};
use std::sync::atomic::Ordering;
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
        MonitorFromPoint, MonitorFromWindow,
    },
    UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Monitor {
    /// Physical bounds on the virtual desktop. The primary monitor starts at
    /// (0, 0), and one on its left or above it has a negative origin.
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// Screenshot dimensions in logical pixels.
    pub size: (u32, u32),
}

impl Monitor {
    pub fn new(bounds: RECT, dpi: u32) -> Option<Self> {
        let width = u32::try_from(bounds.right - bounds.left).ok()?;
        let height = u32::try_from(bounds.bottom - bounds.top).ok()?;
        let dpi = if dpi == 0 { 96 } else { dpi };
        let logical = |physical: u32| {
            ((f64::from(physical) * 96. / f64::from(dpi)).round() as u32).clamp(1, physical.max(1))
        };
        (width > 0 && height > 0).then(|| Self {
            left: bounds.left,
            top: bounds.top,
            width,
            height,
            size: (logical(width), logical(height)),
        })
    }

    /// Physical pixels per screenshot pixel on each axis.
    pub fn scale(&self) -> (f64, f64) {
        (
            f64::from(self.width) / f64::from(self.size.0),
            f64::from(self.height) / f64::from(self.size.1),
        )
    }

    pub fn scaled(&self) -> bool {
        self.size != (self.width, self.height)
    }

    /// The physical pixel at the center of a screenshot pixel, or of a place
    /// between two of them.
    pub fn to_physical<T: Into<f64>>(self, (x, y): (T, T)) -> POINT {
        let (sx, sy) = self.scale();
        let at = |value: T, scale: f64, origin: i32, extent: u32| {
            let offset = ((value.into() + 0.5) * scale).floor() as i64;
            origin + offset.clamp(0, i64::from(extent) - 1) as i32
        };
        POINT {
            x: at(x, sx, self.left, self.width),
            y: at(y, sy, self.top, self.height),
        }
    }

    /// In physical desktop coordinates, which also position the windows of a
    /// per-monitor DPI-aware host.
    pub fn area(&self) -> DisplayArea {
        DisplayArea {
            left: f64::from(self.left),
            top: f64::from(self.top),
            width: f64::from(self.width),
            height: f64::from(self.height),
            scale: self.scale().0,
        }
    }

    /// The tolerance for pointer checks, two screenshot pixels as on macOS.
    pub fn tolerance(&self) -> f64 {
        let (sx, sy) = self.scale();
        2. * sx.max(sy)
    }

    /// Clip physical window bounds to the monitor in screenshot pixels.
    /// Round outwards: a partly covered pixel belongs to the window above it.
    pub fn window(&self, owner: i32, id: u32, bounds: RECT) -> Option<DesktopWindow> {
        let (sx, sy) = self.scale();
        let clip = |value: f64, limit: u32| value.clamp(0., f64::from(limit)) as u32;
        let left = clip(
            (f64::from(bounds.left - self.left) / sx).floor(),
            self.size.0,
        );
        let top = clip((f64::from(bounds.top - self.top) / sy).floor(), self.size.1);
        let right = clip(
            (f64::from(bounds.right - self.left) / sx).ceil(),
            self.size.0,
        );
        let bottom = clip(
            (f64::from(bounds.bottom - self.top) / sy).ceil(),
            self.size.1,
        );
        (left < right && top < bottom).then_some(DesktopWindow {
            owner,
            id,
            left,
            top,
            right,
            bottom,
        })
    }
}

fn bounds(monitor: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: GetMonitorInfoW accepts any handle and writes only to the
    // initialized structure.
    unsafe { GetMonitorInfoW(monitor, &raw mut info) }
        .as_bool()
        .then_some(info.rcMonitor)
}

fn describe(monitor: HMONITOR) -> Option<Monitor> {
    let bounds = bounds(monitor)?;
    let (mut dpi, mut unused) = (0, 0);
    // SAFETY: GetDpiForMonitor writes only to the two locals.
    if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut unused) }
        .is_err()
    {
        dpi = 96;
    }
    Monitor::new(bounds, dpi)
}

fn primary() -> Option<Monitor> {
    // SAFETY: MonitorFromPoint takes a point by value.
    describe(unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) })
}

/// The monitor that shows most of the window, even while it is minimized.
fn showing(window: HWND) -> Option<Monitor> {
    // SAFETY: MonitorFromWindow accepts any handle and then falls back.
    describe(unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY) })
}

/// The closest place that the pointer can take. Monitors of different sizes
/// leave gaps on the virtual desktop, and a straight path can cross one.
pub(super) fn reachable(point: POINT) -> POINT {
    // SAFETY: MonitorFromPoint takes a point by value.
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    bounds(monitor).map_or(point, |bounds| inside(point, bounds))
}

fn inside(point: POINT, bounds: RECT) -> POINT {
    let within = |value: i32, first: i32, end: i32| value.min(end - 1).max(first);
    POINT {
        x: within(point.x, bounds.left, bounds.right),
        y: within(point.y, bounds.top, bounds.bottom),
    }
}

impl Shared {
    /// The controlled monitor at this moment. Read it once for each conversion
    /// of a point: it changes with the foreground window.
    pub(super) fn controlled(&self) -> Option<Monitor> {
        if !self.follows.load(Ordering::Relaxed) {
            return primary();
        }
        // The empty desktop spans every monitor. The primary one has the
        // taskbar, where the next application can be opened.
        self.identities.last_front().map_or_else(primary, showing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn screenshots_use_logical_pixels_at_every_display_scale() {
        let full_hd = rect(0, 0, 1920, 1080);
        for (dpi, size) in [
            (96, (1920, 1080)),
            (120, (1536, 864)),
            (144, (1280, 720)),
            (192, (960, 540)),
            (0, (1920, 1080)),
        ] {
            assert_eq!(Monitor::new(full_hd, dpi).unwrap().size, size, "{dpi} dpi");
        }
        assert!(!Monitor::new(full_hd, 96).unwrap().scaled());
        assert!(Monitor::new(full_hd, 144).unwrap().scaled());
        assert_eq!(Monitor::new(rect(0, 0, 0, 1080), 96), None);
    }

    #[test]
    fn a_screenshot_pixel_maps_to_the_physical_pixel_at_its_center() {
        let monitor = Monitor::new(rect(0, 0, 2880, 1800), 192).unwrap();
        assert_eq!(monitor.size, (1440, 900));
        let point = |x, y| {
            let p = monitor.to_physical((x, y));
            (p.x, p.y)
        };
        assert_eq!(point(0, 0), (1, 1));
        assert_eq!(point(100, 50), (201, 101));
        assert_eq!(point(1439, 899), (2879, 1799));
        // Gesture validation rejects these, but never leave the monitor.
        assert_eq!(point(5000, 5000), (2879, 1799));
        let identity = Monitor::new(rect(0, 0, 1920, 1080), 96).unwrap();
        let p = identity.to_physical((640, 360));
        assert_eq!((p.x, p.y), (640, 360));
    }

    #[test]
    fn window_bounds_round_outwards_and_stay_on_the_monitor() {
        let monitor = Monitor::new(rect(0, 0, 1920, 1080), 144).unwrap();
        let window = |bounds| {
            monitor
                .window(-7, 9, bounds)
                .map(|w| (w.left, w.top, w.right, w.bottom))
        };
        assert_eq!(window(rect(151, 75, 451, 376)), Some((100, 50, 301, 251)));
        assert_eq!(window(rect(-200, -10, 300, 100)), Some((0, 0, 200, 67)));
        assert_eq!(
            window(rect(1800, 1000, 2400, 1400)),
            Some((1200, 666, 1280, 720))
        );
        // A window on another monitor has no part on this one.
        assert_eq!(window(rect(1920, 0, 3840, 1080)), None);
        assert_eq!(window(rect(-1920, 0, 0, 1080)), None);
    }

    #[test]
    fn a_monitor_left_of_or_above_the_primary_one_keeps_its_own_coordinates() {
        // 4K at 200%, on the left of the primary monitor and a little higher.
        let monitor = Monitor::new(rect(-3840, -300, 0, 1860), 192).unwrap();
        assert_eq!(monitor.size, (1920, 1080));
        let point = |x, y| {
            let p = monitor.to_physical((x, y));
            (p.x, p.y)
        };
        assert_eq!(point(0, 0), (-3839, -299));
        assert_eq!(point(1919, 1079), (-1, 1859));
        assert_eq!(point(5000, 5000), (-1, 1859));
        let window = |bounds| {
            monitor
                .window(-7, 9, bounds)
                .map(|w| (w.left, w.top, w.right, w.bottom))
        };
        assert_eq!(
            window(rect(-3640, -100, -1640, 900)),
            Some((100, 100, 1100, 600))
        );
        assert_eq!(window(rect(0, 0, 1920, 1080)), None);
        let area = monitor.area();
        assert_eq!((area.left, area.top, area.scale), (-3840., -300., 2.));
        // Same size and scale, another place: never the same display.
        let twin = Monitor::new(rect(0, -300, 3840, 1860), 192).unwrap();
        assert_eq!(twin.size, monitor.size);
        assert_ne!(twin.area(), area);
    }

    #[test]
    fn the_pointer_goes_around_the_gap_between_two_monitors() {
        let small = rect(-1280, 0, 0, 720);
        let moved = |x, y| {
            let p = inside(POINT { x, y }, small);
            (p.x, p.y)
        };
        assert_eq!(moved(-5, 900), (-5, 719));
        assert_eq!(moved(10, -3), (-1, 0));
        assert_eq!(moved(-1280, 300), (-1280, 300));
    }

    #[test]
    fn the_primary_monitor_is_controlled_until_the_host_follows_a_window() {
        let desktop = Shared::test();
        let Some(primary) = primary() else { return };
        assert_eq!(desktop.controlled(), Some(primary));
        desktop.follows.store(true, Ordering::Relaxed);
        // A machine without an open window still has a monitor to control.
        assert!(desktop.controlled().is_some());
    }
}
