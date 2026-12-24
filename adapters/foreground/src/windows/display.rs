//! The primary monitor in physical pixels and in screenshot pixels.
//! A per-monitor DPI-aware process sees physical coordinates everywhere. The
//! screenshot is scaled to logical pixels so that models see the same layout
//! at every display scale.
use crate::{DesktopWindow, DisplayArea};
use windows::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint},
    UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Monitor {
    /// Physical bounds on the virtual desktop. The primary monitor starts at
    /// (0, 0), but keep the origin explicit.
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

pub(super) fn primary() -> Option<Monitor> {
    // SAFETY: MonitorFromPoint takes a point by value. GetMonitorInfoW and
    // GetDpiForMonitor write only to the initialized structures passed in.
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &raw mut info).as_bool() {
            return None;
        }
        let (mut dpi, mut unused) = (0, 0);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut unused).is_err() {
            dpi = 96;
        }
        Monitor::new(info.rcMonitor, dpi)
    }
}

/// The controlled monitor in physical desktop coordinates, which also position
/// the windows of a per-monitor DPI-aware host.
pub(super) fn area() -> Option<DisplayArea> {
    let monitor = primary()?;
    let (scale, _) = monitor.scale();
    Some(DisplayArea {
        left: f64::from(monitor.left),
        top: f64::from(monitor.top),
        width: f64::from(monitor.width),
        height: f64::from(monitor.height),
        scale,
    })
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
}
