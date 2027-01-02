//! Screenshots of the controlled monitor and the visible windows on it.
//!
//! The host's own windows are excluded from capture while a request reads
//! frames, as macOS excludes the host app. If Windows refuses, the frame falls
//! back to a composited image, as on Linux, and lists the host's bounds instead.
use super::{
    Shared,
    display::Monitor,
    focus::{self, Identities},
};
use crate::{AppId, Error, Frame, FrameReader, Result, Surfaces};
use image::RgbImage;
use std::sync::Arc;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmFlush, DwmGetWindowAttribute},
            Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
                DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HALFTONE, HBITMAP, HDC, HGDIOBJ,
                ReleaseDC, SRCCOPY, SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt,
            },
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GWL_EXSTYLE, GetWindowDisplayAffinity, GetWindowLongW, GetWindowRect,
            IsIconic, IsWindowVisible, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
            WS_EX_LAYERED, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
        },
    },
    core::BOOL,
};

// Matches the macOS window list limit.
const MAX_WINDOWS: usize = 256;

/// One reader per active request. Dropping it lets the host appear in other
/// screen captures again.
pub(super) struct Capture {
    desktop: Arc<Shared>,
    hidden: Vec<isize>,
}

impl FrameReader for Capture {
    fn capture(&mut self, app: AppId) -> Result<Frame> {
        let desktop = self.desktop.clone();
        let failed = |cause| desktop.host.failed("video", cause, Error::Capture);
        let monitor = desktop.controlled().ok_or_else(|| failed("no monitor"))?;
        let listed = desktop_windows(&desktop.identities);
        let excluded = self.exclude(&listed);
        let pixels = grab(&monitor).ok_or_else(|| failed("screen copy failed"))?;
        let mut screen = Frame {
            keyboard_owner: desktop.identities.front(),
            display: Some(monitor.area()),
            pixels,
            surfaces: Surfaces::Listed,
            windows: Vec::new(),
            background: Vec::new(),
            panels: Vec::new(),
        };
        let mut own = Vec::new();
        for found in &listed {
            let Some(window) = monitor.window(found.owner, found.handle as u32, found.bounds)
            else {
                continue;
            };
            if found.own {
                own.push(window);
            } else if found.topmost {
                screen.panels.push(window);
            } else if window.owner == app {
                screen.windows.push(window);
            } else {
                screen.background.push(window);
            }
        }
        if !excluded {
            // The pixels may show the host. Without exclusion, prove nothing from
            // window bounds and compare the whole display instead.
            screen.surfaces = Surfaces::Composited { own };
            screen.windows.clear();
            screen.background.clear();
            screen.panels.clear();
        }
        Ok(screen)
    }
}

impl Capture {
    pub fn new(desktop: Arc<Shared>) -> Self {
        Self {
            desktop,
            hidden: Vec::new(),
        }
    }

    // Exclude every visible window of the host, including new overlays. False if
    // any of them may still appear in the image. Read the affinity of each
    // window: a recreated overlay can reuse a handle value.
    fn exclude(&mut self, listed: &[Listed]) -> bool {
        let mut excluded = true;
        let mut changed = false;
        for window in listed.iter().filter(|w| w.own) {
            let handle = hwnd(window.handle);
            let mut affinity = 0;
            // SAFETY: the pointer refers to a local u32 during the call.
            if unsafe { GetWindowDisplayAffinity(handle, &raw mut affinity) }.is_ok()
                && affinity == WDA_EXCLUDEFROMCAPTURE.0
            {
                continue;
            }
            // SAFETY: the handle belongs to this process, which the function
            // requires. A closed window only makes the call fail.
            if unsafe { SetWindowDisplayAffinity(handle, WDA_EXCLUDEFROMCAPTURE) }.is_ok() {
                if !self.hidden.contains(&window.handle) {
                    self.hidden.push(window.handle);
                }
                changed = true;
            } else {
                excluded = false;
            }
        }
        if changed {
            // Wait for the compositor to apply the new affinity.
            // SAFETY: no arguments.
            let _ = unsafe { DwmFlush() };
        }
        excluded
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        for handle in self.hidden.drain(..) {
            // SAFETY: as in `exclude`. A closed window only makes this fail.
            let _ = unsafe { SetWindowDisplayAffinity(hwnd(handle), WDA_NONE) };
        }
    }
}

fn hwnd(handle: isize) -> HWND {
    HWND(handle as *mut _)
}

/// A visible top-level window in physical pixels, front to back.
struct Listed {
    handle: isize,
    owner: i32,
    bounds: RECT,
    topmost: bool,
    own: bool,
}

fn desktop_windows(identities: &Identities) -> Vec<Listed> {
    unsafe extern "system" fn collect(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `desktop_windows` passes a live Vec for the whole enumeration.
        let found = unsafe { &mut *(found.0 as *mut Vec<HWND>) };
        found.push(window);
        BOOL::from(found.len() < 4 * MAX_WINDOWS)
    }
    let mut handles: Vec<HWND> = Vec::new();
    // SAFETY: the callback only runs during this call and receives the Vec.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM((&raw mut handles) as isize)) };
    handles
        .into_iter()
        .filter_map(|window| describe(window, identities))
        .take(MAX_WINDOWS)
        .collect()
}

fn describe(window: HWND, identities: &Identities) -> Option<Listed> {
    // SAFETY: each call accepts any handle value and only writes to locals.
    unsafe {
        if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
            return None;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            // Another virtual desktop or a suspended app.
            return None;
        }
        let style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
        let own = focus::own(window);
        let passthrough = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
        if !own && style & passthrough == passthrough {
            // Click-through overlays cannot receive a gesture.
            return None;
        }
        let mut bounds = RECT::default();
        // The extended frame excludes the invisible resize borders.
        if DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut bounds).cast(),
            size_of::<RECT>() as u32,
        )
        .is_err()
            && GetWindowRect(window, &raw mut bounds).is_err()
        {
            return None;
        }
        Some(Listed {
            handle: window.0 as isize,
            owner: identities.of(window),
            bounds,
            topmost: style & WS_EX_TOPMOST.0 != 0,
            own,
        })
    }
}

// Releases GDI objects in reverse order of creation, on every path.
struct Gdi {
    screen: HDC,
    memory: HDC,
    bitmap: Option<HBITMAP>,
    previous: Option<HGDIOBJ>,
}

impl Drop for Gdi {
    fn drop(&mut self) {
        // SAFETY: each object was created by `grab` and is released once.
        unsafe {
            if let Some(previous) = self.previous {
                SelectObject(self.memory, previous);
            }
            if let Some(bitmap) = self.bitmap {
                let _ = DeleteObject(bitmap.into());
            }
            if !self.memory.is_invalid() {
                let _ = DeleteDC(self.memory);
            }
            ReleaseDC(None, self.screen);
        }
    }
}

fn grab(monitor: &Monitor) -> Option<RgbImage> {
    let (width, height) = monitor.size;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: i32::try_from(width).ok()?,
            // Negative height: rows run top to bottom.
            biHeight: -i32::try_from(height).ok()?,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the DIB section stays selected into `memory` until `Gdi` drops,
    // so `bits` points to width × height BGRA pixels while it is read. The
    // cursor is never part of a BitBlt from the screen.
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let mut gdi = Gdi {
            screen,
            memory: CreateCompatibleDC(Some(screen)),
            bitmap: None,
            previous: None,
        };
        if gdi.memory.is_invalid() {
            return None;
        }
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(
            Some(gdi.memory),
            &raw const info,
            DIB_RGB_COLORS,
            &raw mut bits,
            None,
            0,
        )
        .ok()?;
        gdi.bitmap = Some(bitmap);
        gdi.previous = Some(SelectObject(gdi.memory, bitmap.into()));
        let (w, h) = (width as i32, height as i32);
        let copied = if monitor.scaled() {
            SetStretchBltMode(gdi.memory, HALFTONE);
            let _ = SetBrushOrgEx(gdi.memory, 0, 0, None);
            StretchBlt(
                gdi.memory,
                0,
                0,
                w,
                h,
                Some(screen),
                monitor.left,
                monitor.top,
                monitor.width as i32,
                monitor.height as i32,
                SRCCOPY,
            )
            .as_bool()
        } else {
            BitBlt(
                gdi.memory,
                0,
                0,
                w,
                h,
                Some(screen),
                monitor.left,
                monitor.top,
                SRCCOPY,
            )
            .is_ok()
        };
        if !copied || bits.is_null() {
            return None;
        }
        let bgra =
            std::slice::from_raw_parts(bits.cast::<u8>(), width as usize * height as usize * 4);
        let (pixels, _) = bgra.as_chunks::<4>();
        let rgb = pixels.iter().flat_map(|&[b, g, r, _]| [r, g, b]).collect();
        RgbImage::from_raw(width, height, rgb)
    }
}
