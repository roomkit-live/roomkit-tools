//! Windows through Win32 and `WinRT`: the clipboard, keystrokes, the window the
//! person works in, captures, the cameras, the sound, the selection and
//! notifications.
//!
//! This is the desktop crate's only unsafe code: Win32 has no safe interface.
//! Each unsafe block calls Win32 with arguments built just before it, and
//! says why the call is sound. Every function here blocks; the desktop runs
//! them on a blocking thread.
#![expect(unsafe_code, reason = "Win32 has no safe interface")]

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use roomkit_tools_core::ToolError;
use tokio_util::sync::CancellationToken;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Devices::Enumeration::{DeviceClass, DeviceInformation};
use windows::Foundation::{AsyncStatus, IAsyncAction, IAsyncOperation};
use windows::Media::Capture::{
    MediaCapture, MediaCaptureInitializationSettings, StreamingCaptureMode,
};
use windows::Media::MediaProperties::ImageEncodingProperties;
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::Foundation::{
    CloseHandle, E_ACCESSDENIED, GlobalFree, HANDLE, HGLOBAL, HWND, RECT, RPC_E_CHANGED_MODE,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HBITMAP, HDC,
    HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_C, VK_CONTROL, VK_INSERT, VK_MEDIA_NEXT_TRACK,
    VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_SHIFT, VK_V,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDNEXT, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetSystemMetrics, GetWindow,
    GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, PW_RENDERFULLCONTENT, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNORMAL,
    WS_EX_TOOLWINDOW,
};
use windows::core::{HRESULT, HSTRING, PCWSTR, PWSTR, RuntimeType};

use crate::CameraInfo;
use crate::camera::MAX_CAMERAS;
use crate::capture::MAX_CAPTURE_BYTES;
use crate::local::Shot;
use crate::macos::{Selected, Selection};
use crate::types::{MediaAction, ScreenCaptureTarget};

/// Attempts to open the clipboard, which another application (a clipboard
/// manager, typically) may hold for a moment.
const OPEN_ATTEMPTS: u32 = 10;
const OPEN_RETRY: Duration = Duration::from_millis(20);
/// How long a Ctrl+C has to reach the clipboard.
const COPY_WITHIN: Duration = Duration::from_secs(1);
/// Windows below the one in front looked at for the person's.
const MAX_WINDOWS: usize = 512;
/// The notifications of timers come from Windows `PowerShell`, which every
/// Windows registers: an application without a Start menu entry of its own
/// cannot show one.
const NOTIFIER: &str =
    r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe";

/// How long a camera runs before its photo, for its exposure to settle: the
/// first frames of most cameras are dark.
const CAMERA_WARM_UP: Duration = Duration::from_secs(1);
/// How often a wait on the camera looks at the cancellation token and the deadline.
const CAMERA_TICK: Duration = Duration::from_millis(20);
/// Media Foundation's answer when another application holds the camera.
const MF_E_HW_MFT_FAILED_START_STREAMING: HRESULT = HRESULT(0xC00D_3704_u32.cast_signed());
const CAMERA_PERMISSION: &str = "Windows does not let desktop applications use the camera. Turn on Settings > Privacy & security > Camera > Let desktop apps access your camera, then try again.";

fn failed(operation: &'static str, error: windows::core::Error) -> ToolError {
    ToolError::Io {
        operation,
        source: std::io::Error::other(error),
    }
}

/// The clipboard, open on this thread until dropped.
struct Clipboard;

impl Clipboard {
    fn open() -> Result<Self, ToolError> {
        for _ in 0..OPEN_ATTEMPTS {
            // SAFETY: OpenClipboard takes no pointer; no owner window ties the
            // clipboard to this thread until CloseClipboard.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            std::thread::sleep(OPEN_RETRY);
        }
        Err(ToolError::UnsupportedResource(
            "Another application holds the clipboard; try again in a moment.".into(),
        ))
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard in `open`.
        drop(unsafe { CloseClipboard() });
    }
}

/// The clipboard's text as UTF-8, cut at `max_bytes`, and whether it was cut.
pub(crate) fn read_clipboard(max_bytes: usize) -> Result<(Vec<u8>, bool), ToolError> {
    let _open = Clipboard::open()?;
    // SAFETY: the clipboard is open on this thread; the handle it returns
    // belongs to the clipboard and is only read below, before it closes.
    let Ok(data) = (unsafe { GetClipboardData(u32::from(CF_UNICODETEXT.0)) }) else {
        return Ok((Vec::new(), false));
    };
    let block = HGLOBAL(data.0);
    // SAFETY: `block` is the clipboard's memory, valid while it is open.
    let pointer = unsafe { GlobalLock(block) }.cast::<u16>();
    if pointer.is_null() {
        return Ok((Vec::new(), false));
    }
    // SAFETY: GlobalLock returned the start of the block, `GlobalSize` bytes
    // long and locked until GlobalUnlock; it is only read, as UTF-16 units.
    let text = unsafe {
        let units = std::slice::from_raw_parts(pointer, GlobalSize(block) / 2);
        let end = units
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(units.len());
        let text = String::from_utf16_lossy(units.get(..end).unwrap_or_default());
        drop(GlobalUnlock(block));
        text
    };
    let mut bytes = text.into_bytes();
    let truncated = bytes.len() > max_bytes;
    bytes.truncate(max_bytes);
    Ok((bytes, truncated))
}

/// Put `text` on the clipboard as Unicode text.
pub(crate) fn write_clipboard(text: &str) -> Result<(), ToolError> {
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: GlobalAlloc takes a size; the block is freed below unless the
    // clipboard accepts it, which then owns it.
    let block = unsafe { GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) }
        .map_err(|error| failed("allocate the clipboard's text", error))?;
    let free = |error: ToolError| {
        // SAFETY: the block is still this function's: the clipboard refused it.
        drop(unsafe { GlobalFree(Some(block)) });
        error
    };
    // SAFETY: `block` was just allocated with room for every unit.
    let pointer = unsafe { GlobalLock(block) }.cast::<u16>();
    if pointer.is_null() {
        return Err(free(ToolError::Io {
            operation: "write the clipboard's text",
            source: std::io::Error::last_os_error(),
        }));
    }
    // SAFETY: `pointer` starts a locked block of `units.len()` units, which
    // does not overlap `units`.
    unsafe {
        std::ptr::copy_nonoverlapping(units.as_ptr(), pointer, units.len());
        drop(GlobalUnlock(block));
    }
    let open = Clipboard::open().map_err(free)?;
    // SAFETY: the clipboard is open on this thread.
    unsafe { EmptyClipboard() }.map_err(|error| free(failed("empty the clipboard", error)))?;
    // SAFETY: the clipboard is open and empty; on success it owns `block`.
    unsafe { SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(block.0))) }
        .map_err(|error| free(failed("put the text on the clipboard", error)))?;
    drop(open);
    Ok(())
}

fn key(key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// A key pressed alone, with no flag.
const PLAIN: KEYBD_EVENT_FLAGS = KEYBD_EVENT_FLAGS(0);

/// Executables of terminals, where Ctrl+C interrupts the program running and
/// Ctrl+V may reach it: the console's shells, Windows Terminal, mintty (Git
/// Bash, Cygwin, MSYS2), `PuTTY` and `KiTTY`, `ConEmu`, `WezTerm`, Alacritty.
const TERMINALS: [&str; 13] = [
    "windowsterminal",
    "openconsole",
    "conhost",
    "cmd",
    "powershell",
    "pwsh",
    "mintty",
    "putty",
    "kitty",
    "conemu",
    "conemu64",
    "wezterm-gui",
    "alacritty",
];

/// Whether `window` is a terminal's: the console's own window class, or a
/// terminal's executable.
fn terminal(window: HWND) -> bool {
    let mut class = [0_u16; 64];
    // SAFETY: `class` has room for the name the call writes, cut to its size.
    let length = unsafe { GetClassNameW(window, &mut class) };
    let console = usize::try_from(length)
        .ok()
        .and_then(|length| class.get(..length))
        .is_some_and(|name| String::from_utf16_lossy(name) == "ConsoleWindowClass");
    console
        || process_path(window_process(window))
            .and_then(|path| {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().to_lowercase())
            })
            .is_some_and(|stem| TERMINALS.contains(&stem.as_str()))
}

/// Why Windows lets a keystroke through to no window.
const KEYS_REFUSED: &str =
    "the window in front runs as administrator, above this application, or the session is locked";

/// Press `keys` in order, then release them in reverse. False when Windows
/// let not every event through: see [`KEYS_REFUSED`].
fn press(keys: &[(VIRTUAL_KEY, KEYBD_EVENT_FLAGS)]) -> bool {
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&(down, flags)| key(down, flags))
        .chain(
            keys.iter()
                .rev()
                .map(|&(up, flags)| key(up, flags | KEYEVENTF_KEYUP)),
        )
        .collect();
    let size = i32::try_from(size_of::<INPUT>()).unwrap_or(i32::MAX);
    // SAFETY: the inputs are keyboard events built above, of INPUT's size.
    let sent = unsafe { SendInput(&inputs, size) };
    usize::try_from(sent).is_ok_and(|sent| sent == inputs.len())
}

/// Paste in the window in front: Ctrl+V, or Shift+Insert in a terminal,
/// where Ctrl+V may reach the program running. Returns the keys pressed.
pub(crate) fn press_paste() -> Result<&'static str, ToolError> {
    // SAFETY: GetForegroundWindow takes nothing.
    let front = unsafe { GetForegroundWindow() };
    let (keys, pressed) = if terminal(front) {
        (
            [(VK_SHIFT, PLAIN), (VK_INSERT, KEYEVENTF_EXTENDEDKEY)],
            "shift+insert",
        )
    } else {
        ([(VK_CONTROL, PLAIN), (VK_V, PLAIN)], "ctrl+v")
    };
    if press(&keys) {
        Ok(pressed)
    } else {
        Err(ToolError::AccessRefused(format!(
            "Windows refused the paste keystroke: {KEYS_REFUSED}. The text is on the clipboard: the person can paste it with Ctrl+V."
        )))
    }
}

/// Press a media key for the player in use.
pub(crate) fn control_media(action: MediaAction) -> Result<(), ToolError> {
    let key = match action {
        MediaAction::PlayPause => VK_MEDIA_PLAY_PAUSE,
        MediaAction::Next => VK_MEDIA_NEXT_TRACK,
        MediaAction::Previous => VK_MEDIA_PREV_TRACK,
    };
    if press(&[(key, KEYEVENTF_EXTENDEDKEY)]) {
        Ok(())
    } else {
        Err(ToolError::AccessRefused(format!(
            "Windows refused the media key: {KEYS_REFUSED}."
        )))
    }
}

/// The window the person works in: the one in front, or, when that one is
/// this application's own, the highest other window that is shown.
fn person_window() -> Option<HWND> {
    let own = std::process::id();
    // SAFETY: GetForegroundWindow takes nothing.
    let front = unsafe { GetForegroundWindow() };
    if front.is_invalid() {
        return None;
    }
    if window_process(front) != own {
        return Some(front);
    }
    let mut window = front;
    for _ in 0..MAX_WINDOWS {
        // SAFETY: GetWindow reads the window list; a closed window is an error.
        window = unsafe { GetWindow(window, GW_HWNDNEXT) }.ok()?;
        if window.is_invalid() {
            return None;
        }
        if window_process(window) != own && shown(window) {
            return Some(window);
        }
    }
    None
}

fn window_process(window: HWND) -> u32 {
    let mut process = 0_u32;
    // SAFETY: `process` outlives the call, which writes the window's process.
    unsafe { GetWindowThreadProcessId(window, Some(&raw mut process)) };
    process
}

/// Whether a window is one the person sees and works in: shown, neither
/// minimized nor hidden by the system (cloaked), not a tool window, titled.
fn shown(window: HWND) -> bool {
    let mut cloaked = 0_u32;
    let size = u32::try_from(size_of::<u32>()).unwrap_or(4);
    // SAFETY: these read a window's state; `cloaked` outlives the call and
    // has the attribute's size.
    unsafe {
        let style = u32::from_ne_bytes(GetWindowLongW(window, GWL_EXSTYLE).to_ne_bytes());
        IsWindowVisible(window).as_bool()
            && !IsIconic(window).as_bool()
            && style & WS_EX_TOOLWINDOW.0 == 0
            && GetWindowTextLengthW(window) > 0
            && DwmGetWindowAttribute(
                window,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast::<c_void>(),
                size,
            )
            .map_or(true, |()| cloaked == 0)
    }
}

fn window_title(window: HWND) -> Option<String> {
    // SAFETY: reads the title's length.
    let length = unsafe { GetWindowTextLengthW(window) };
    let mut title = vec![0_u16; usize::try_from(length).ok()? + 1];
    // SAFETY: `title` has room for the title and its terminating zero.
    let copied = unsafe { GetWindowTextW(window, &mut title) };
    let title = String::from_utf16_lossy(title.get(..usize::try_from(copied).ok()?)?);
    (!title.trim().is_empty()).then_some(title)
}

/// A process's executable.
fn process_path(process: u32) -> Option<PathBuf> {
    // SAFETY: opens the process to read its name only; closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) }.ok()?;
    let mut path = vec![0_u16; 32 * 1024];
    let mut length = u32::try_from(path.len()).unwrap_or(u32::MAX);
    // SAFETY: `path` has `length` units; the call writes at most that many
    // and sets `length` to the units written.
    let named = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &raw mut length,
        )
    };
    // SAFETY: `handle` was opened above and is not used after.
    drop(unsafe { CloseHandle(handle) });
    named.ok()?;
    let path = String::from_utf16_lossy(path.get(..usize::try_from(length).ok()?)?);
    Some(PathBuf::from(path))
}

/// An executable's product description, "Google Chrome" for chrome.exe.
fn file_description(path: &Path) -> Option<String> {
    let file = HSTRING::from(path.as_os_str());
    // SAFETY: reads the size of the file's version information.
    let size = unsafe { GetFileVersionInfoSizeW(&file, None) };
    if size == 0 {
        return None;
    }
    let mut info = vec![0_u8; usize::try_from(size).ok()?];
    // SAFETY: `info` has the `size` bytes the call writes.
    unsafe { GetFileVersionInfoW(&file, None, size, info.as_mut_ptr().cast::<c_void>()) }.ok()?;
    let mut value: *mut c_void = std::ptr::null_mut();
    let mut length = 0_u32;
    // SAFETY: `info` holds version information; the call points `value` into
    // it, at `length` bytes of (language, code page) pairs.
    let found = unsafe {
        VerQueryValueW(
            info.as_ptr().cast::<c_void>(),
            &HSTRING::from(r"\VarFileInfo\Translation"),
            &raw mut value,
            &raw mut length,
        )
    };
    if !found.as_bool() || value.is_null() || length < 4 {
        return None;
    }
    // SAFETY: `value` points at least four bytes into `info`: the first pair.
    let (language, page) = unsafe {
        let pair = value.cast::<u16>();
        (pair.read_unaligned(), pair.add(1).read_unaligned())
    };
    let query = format!(r"\StringFileInfo\{language:04x}{page:04x}\FileDescription");
    // SAFETY: as above; `value` now points at `length` UTF-16 units, the
    // description and its terminating zero, inside `info`.
    let description = unsafe {
        if !VerQueryValueW(
            info.as_ptr().cast::<c_void>(),
            &HSTRING::from(query),
            &raw mut value,
            &raw mut length,
        )
        .as_bool()
            || value.is_null()
        {
            return None;
        }
        let units = std::slice::from_raw_parts(value.cast::<u16>(), usize::try_from(length).ok()?);
        let end = units
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(units.len());
        String::from_utf16_lossy(units.get(..end)?)
    };
    let description = description.trim().to_owned();
    (!description.is_empty()).then_some(description)
}

/// The application a window belongs to, by its product name. A Store app's
/// window belongs to its frame host: its title names the app.
fn application(window: HWND) -> Option<String> {
    let path = process_path(window_process(window))?;
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    if stem.eq_ignore_ascii_case("ApplicationFrameHost") {
        return window_title(window);
    }
    file_description(&path).or(Some(stem))
}

/// The window the person works in: its application and title.
pub(crate) fn active_window() -> (Option<String>, Option<String>) {
    match person_window() {
        Some(window) => (application(window), window_title(window)),
        None => (None, None),
    }
}

/// This thread aware of each display's own scale while it lives, so sizes
/// and pixels are the screen's own.
struct PhysicalPixels(DPI_AWARENESS_CONTEXT);

impl PhysicalPixels {
    fn enter() -> Self {
        // SAFETY: changes this thread's awareness only; restored on drop.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for PhysicalPixels {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: restores the context `enter` replaced.
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

/// A device context and bitmap of `width` by `height`, freed on drop.
struct Canvas {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    width: i32,
    height: i32,
}

impl Canvas {
    fn new(width: i32, height: i32) -> Result<Self, ToolError> {
        let unavailable = || {
            ToolError::UnsupportedResource(
                "Windows gave no access to the screen: is the person's session unlocked?".into(),
            )
        };
        // SAFETY: GDI calls on handles made here, each checked; drop frees them.
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                return Err(unavailable());
            }
            let memory = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            if memory.is_invalid() || bitmap.is_invalid() {
                if !bitmap.is_invalid() {
                    let _ = DeleteObject(bitmap.into());
                }
                if !memory.is_invalid() {
                    let _ = DeleteDC(memory);
                }
                ReleaseDC(None, screen);
                return Err(unavailable());
            }
            let previous = SelectObject(memory, bitmap.into());
            Ok(Self {
                screen,
                memory,
                bitmap,
                previous,
                width,
                height,
            })
        }
    }

    /// The canvas as RGBA rows, top first.
    fn pixels(&self) -> Result<Vec<u8>, ToolError> {
        let width = u32::try_from(self.width).unwrap_or_default();
        let height = u32::try_from(self.height).unwrap_or_default();
        let mut pixels = vec![
            0_u8;
            usize::try_from(u64::from(width) * u64::from(height) * 4)
                .unwrap_or_default()
        ];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or_default(),
                biWidth: self.width,
                // Negative: rows top first.
                biHeight: -self.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        // SAFETY: the bitmap leaves the memory context before GetDIBits reads
        // it, as GetDIBits requires; `pixels` holds its 32-bit rows.
        let lines = unsafe {
            SelectObject(self.memory, self.previous);
            GetDIBits(
                self.memory,
                self.bitmap,
                0,
                height,
                Some(pixels.as_mut_ptr().cast::<c_void>()),
                &raw mut info,
                DIB_RGB_COLORS,
            )
        };
        if u32::try_from(lines).ok() != Some(height) {
            return Err(ToolError::UnsupportedResource(
                "Windows gave no pixels for the capture.".into(),
            ));
        }
        // Windows gives blue, green, red and no alpha.
        for [blue, _, red, alpha] in pixels.as_chunks_mut::<4>().0 {
            std::mem::swap(blue, red);
            *alpha = u8::MAX;
        }
        Ok(pixels)
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: frees what `new` made, the bitmap out of the context first.
        unsafe {
            SelectObject(self.memory, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.memory);
            ReleaseDC(None, self.screen);
        }
    }
}

/// Copy the screen's rectangle at `left`, `top`.
fn grab_screen(left: i32, top: i32, width: i32, height: i32) -> Result<Vec<u8>, ToolError> {
    let canvas = Canvas::new(width, height)?;
    // SAFETY: copies between the two contexts the canvas holds.
    unsafe {
        BitBlt(
            canvas.memory,
            0,
            0,
            width,
            height,
            Some(canvas.screen),
            left,
            top,
            SRCCOPY | CAPTUREBLT,
        )
    }
    .map_err(|error| failed("copy the screen", error))?;
    canvas.pixels()
}

/// Draw `window` itself, even where another window covers it, then keep the
/// part the person sees: without its invisible resizing border.
fn grab_window(window: HWND) -> Result<(i32, i32, Vec<u8>), ToolError> {
    let mut outer = RECT::default();
    let mut visible = RECT::default();
    let size = u32::try_from(size_of::<RECT>()).unwrap_or_default();
    // SAFETY: both rectangles outlive the calls that fill them.
    unsafe {
        GetWindowRect(window, &raw mut outer)
            .map_err(|error| failed("read the window's size", error))?;
        if DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut visible).cast::<c_void>(),
            size,
        )
        .is_err()
        {
            visible = outer;
        }
    }
    let (width, height) = (outer.right - outer.left, outer.bottom - outer.top);
    if width <= 0 || height <= 0 {
        return Err(ToolError::UnsupportedResource(
            "The window in front has no size; capture target \"screen\" instead.".into(),
        ));
    }
    let canvas = Canvas::new(width, height)?;
    // SAFETY: draws the window into the canvas's memory context.
    let drawn = unsafe {
        PrintWindow(
            window,
            canvas.memory,
            PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT),
        )
    };
    let pixels = if drawn.as_bool() {
        canvas.pixels()?
    } else {
        drop(canvas);
        grab_screen(outer.left, outer.top, width, height)?
    };
    let crop = Crop {
        left: (visible.left - outer.left).clamp(0, width),
        top: (visible.top - outer.top).clamp(0, height),
        right: (visible.right - outer.left).clamp(0, width),
        bottom: (visible.bottom - outer.top).clamp(0, height),
    };
    Ok(crop.apply(width, &pixels))
}

/// The part of a captured window to keep.
struct Crop {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Crop {
    /// The kept part of `pixels`, RGBA rows `width` wide: its size and rows.
    fn apply(&self, width: i32, pixels: &[u8]) -> (i32, i32, Vec<u8>) {
        let kept = (self.right - self.left, self.bottom - self.top);
        let to = |value: i32| usize::try_from(value).unwrap_or_default();
        let mut rows = Vec::with_capacity(to(kept.0) * to(kept.1) * 4);
        for row in self.top..self.bottom {
            let start = (to(row) * to(width) + to(self.left)) * 4;
            let end = start + to(kept.0) * 4;
            rows.extend_from_slice(pixels.get(start..end).unwrap_or_default());
        }
        (kept.0, kept.1, rows)
    }
}

/// Capture the window the person works in, or the main display, into `file`
/// as PNG.
pub(crate) fn capture(target: ScreenCaptureTarget, file: &Path) -> Result<Shot, ToolError> {
    let _physical = PhysicalPixels::enter();
    let (width, height, pixels, shot) = match target {
        ScreenCaptureTarget::Screen => {
            // SAFETY: reads the main display's size.
            let (width, height) =
                unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
            let pixels = grab_screen(0, 0, width, height)?;
            (width, height, pixels, Shot::default())
        }
        ScreenCaptureTarget::Window => {
            let window = person_window().ok_or_else(|| {
                ToolError::UnsupportedResource(
                    "No window is in front; capture target \"screen\" instead.".into(),
                )
            })?;
            let (width, height, pixels) = grab_window(window)?;
            let shot = Shot {
                application: application(window),
                title: window_title(window),
            };
            (width, height, pixels, shot)
        }
    };
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        return Err(ToolError::UnsupportedResource(
            "The capture is empty.".into(),
        ));
    };
    image::save_buffer_with_format(
        file,
        &pixels,
        width,
        height,
        image::ExtendedColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|error| ToolError::Io {
        operation: "write the capture",
        source: std::io::Error::other(error),
    })?;
    Ok(shot)
}

/// COM on this thread while it lives.
struct Com(bool);

impl Com {
    fn enter(model: COINIT) -> Result<Self, ToolError> {
        // SAFETY: initializes COM on this thread; undone on drop when it did.
        let started = unsafe { CoInitializeEx(None, model) };
        if started.is_ok() {
            Ok(Self(true))
        } else if started == RPC_E_CHANGED_MODE {
            // Already initialized otherwise on this thread: usable as is.
            Ok(Self(false))
        } else {
            Err(failed("start COM", started.into()))
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the CoInitializeEx of `enter`.
            unsafe { CoUninitialize() };
        }
    }
}

/// The output volume (0 to 100) and whether it is muted, after changing them
/// as asked.
pub(crate) fn audio_volume(
    level: Option<u8>,
    muted: Option<bool>,
) -> Result<(u8, bool), ToolError> {
    let _com = Com::enter(COINIT_MULTITHREADED)?;
    // SAFETY: COM calls on interfaces made here, on a thread where COM runs;
    // a null event context is allowed.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(|error| failed("reach the sound devices", error))?;
        let output = devices
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|_| {
                ToolError::UnsupportedResource("No sound output device is active.".into())
            })?;
        let volume: IAudioEndpointVolume = output
            .Activate(CLSCTX_ALL, None)
            .map_err(|error| failed("reach the output's volume", error))?;
        if let Some(level) = level {
            volume
                .SetMasterVolumeLevelScalar(f32::from(level) / 100.0, std::ptr::null())
                .map_err(|error| failed("set the volume", error))?;
        }
        if let Some(muted) = muted {
            volume
                .SetMute(muted, std::ptr::null())
                .map_err(|error| failed("mute or unmute the output", error))?;
        }
        let scalar = volume
            .GetMasterVolumeLevelScalar()
            .map_err(|error| failed("read the volume", error))?;
        let muted = volume
            .GetMute()
            .map_err(|error| failed("read whether the output is muted", error))?;
        Ok((
            crate::linux::percent(f64::from(scalar) * 100.0),
            muted.as_bool(),
        ))
    }
}

/// The text selected in the window the person works in: through UI
/// Automation where the application offers it, else copied with Ctrl+C.
pub(crate) fn selected_text(max_bytes: usize) -> Result<Selected, ToolError> {
    let window = person_window();
    let application = window.and_then(application);
    let none = |application| Selected {
        way: Selection::None,
        application,
        text: Vec::new(),
        truncated: false,
    };
    // SAFETY: GetForegroundWindow takes nothing.
    let front = unsafe { GetForegroundWindow() };
    if window != Some(front) {
        // This application is in front: the person's selection is not live.
        return Ok(none(application));
    }
    if let Some(text) = automation_selection(window_process(front), max_bytes) {
        let mut bytes = text.into_bytes();
        let truncated = bytes.len() > max_bytes;
        bytes.truncate(max_bytes);
        return Ok(Selected {
            way: if bytes.is_empty() {
                Selection::None
            } else {
                Selection::Selected
            },
            application,
            text: bytes,
            truncated,
        });
    }
    if terminal(front) {
        return Err(ToolError::UnsupportedResource(
            "The terminal in front does not share its selection, and Ctrl+C would interrupt its program: the person copies the text, then the clipboard can be read.".into(),
        ));
    }
    // SAFETY: reads the clipboard's change count.
    let before = unsafe { GetClipboardSequenceNumber() };
    if !press(&[(VK_CONTROL, PLAIN), (VK_C, PLAIN)]) {
        return Err(ToolError::AccessRefused(format!(
            "Windows refused the copy keystroke: {KEYS_REFUSED}."
        )));
    }
    let until = Instant::now() + COPY_WITHIN;
    // SAFETY: reads the clipboard's change count.
    while unsafe { GetClipboardSequenceNumber() } == before {
        if Instant::now() >= until {
            return Ok(none(application));
        }
        std::thread::sleep(OPEN_RETRY);
    }
    let (text, truncated) = read_clipboard(max_bytes)?;
    Ok(Selected {
        way: if text.is_empty() {
            Selection::None
        } else {
            Selection::Copied
        },
        application,
        text,
        truncated,
    })
}

/// The focused element's selection, when its application offers UI
/// Automation's text pattern; `None` when it does not, or when the element is
/// not `process`'s: a window above this application (as administrator) hides
/// its focus, and UI Automation then names an element of another window.
fn automation_selection(process: u32, max_bytes: usize) -> Option<String> {
    let _com = Com::enter(COINIT_MULTITHREADED).ok()?;
    let max_units = i32::try_from(max_bytes).unwrap_or(i32::MAX);
    // SAFETY: COM calls on interfaces made here, on a thread where COM runs.
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let element = automation.GetFocusedElement().ok()?;
        if u32::try_from(element.CurrentProcessId().ok()?).ok()? != process {
            return None;
        }
        let pattern: IUIAutomationTextPattern =
            element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let ranges = pattern.GetSelection().ok()?;
        let mut text = String::new();
        for index in 0..ranges.Length().ok()? {
            let range = ranges.GetElement(index).ok()?;
            let selected = range.GetText(max_units).ok()?;
            text.push_str(&String::from_utf16_lossy(&selected));
        }
        Some(text)
    }
}

/// Open `file` (an application's Start menu entry, or a URL) with the shell,
/// with `parameters`.
pub(crate) fn open(file: &str, parameters: Option<&str>) -> Result<(), ToolError> {
    let _com = Com::enter(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)?;
    let file = HSTRING::from(file);
    let parameters = parameters.map(HSTRING::from);
    let parameters = parameters
        .as_ref()
        .map_or(PCWSTR::null(), |text| PCWSTR(text.as_ptr()));
    // SAFETY: the strings outlive the call; no window owns it.
    let opened = unsafe {
        ShellExecuteW(
            None,
            &HSTRING::from("open"),
            &file,
            parameters,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // Above 32 is success; below, an error code.
    if opened.0 as usize > 32 {
        Ok(())
    } else {
        Err(ToolError::UnsupportedResource(format!(
            "Windows could not open it (error {}).",
            opened.0 as usize
        )))
    }
}

/// Show a notification that stays until the person dismisses it.
pub(crate) fn notify(title: &str, message: &str) -> Result<(), ToolError> {
    let _com = Com::enter(COINIT_MULTITHREADED)?;
    let shown = || -> windows::core::Result<()> {
        let toast = XmlDocument::new()?;
        toast.LoadXml(&HSTRING::from(
            "<toast scenario=\"reminder\"><visual><binding template=\"ToastGeneric\"><text/><text/></binding></visual>\
             <actions><action content=\"OK\" arguments=\"dismiss\" activationType=\"system\"/></actions></toast>",
        ))?;
        let lines = toast.GetElementsByTagName(&HSTRING::from("text"))?;
        for (index, line) in (0_u32..).zip([title, message]) {
            lines
                .Item(index)?
                .AppendChild(&toast.CreateTextNode(&HSTRING::from(line))?)?;
        }
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(NOTIFIER))?
            .Show(&ToastNotification::CreateToastNotification(&toast)?)
    };
    shown().map_err(|error| failed("show the notification", error))
}

/// The cameras Windows enables, in its order: the first is the default one.
pub(crate) fn cameras() -> Result<Vec<CameraInfo>, ToolError> {
    let _com = Com::enter(COINIT_MULTITHREADED)?;
    let listed = || -> windows::core::Result<Vec<CameraInfo>> {
        let found =
            DeviceInformation::FindAllAsyncDeviceClass(DeviceClass::VideoCapture)?.join()?;
        let mut cameras = Vec::new();
        for device in &found {
            if cameras.len() == MAX_CAMERAS {
                break;
            }
            if !device.IsEnabled()? {
                continue;
            }
            cameras.push(CameraInfo {
                name: device.Name()?.to_string_lossy(),
                id: device.Id()?.to_string_lossy(),
                default: cameras.is_empty(),
            });
        }
        Ok(cameras)
    };
    listed().map_err(|error| failed("list the cameras", error))
}

/// A JPEG photo from the camera whose device id is `id`, after it ran for a
/// second.
pub(crate) fn camera_photo(
    id: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, ToolError> {
    let _com = Com::enter(COINIT_MULTITHREADED)?;
    let settings = MediaCaptureInitializationSettings::new()
        .and_then(|settings| {
            settings.SetVideoDeviceId(&HSTRING::from(id))?;
            settings.SetStreamingCaptureMode(StreamingCaptureMode::Video)?;
            Ok(settings)
        })
        .map_err(|error| failed("prepare the camera", error))?;
    let capture = MediaCapture::new().map_err(|error| failed("prepare the camera", error))?;
    let opened = capture
        .InitializeWithSettingsAsync(&settings)
        .map_err(|error| camera_refused(&error))?;
    finish(&opened, deadline, cancel, |error| camera_refused(&error))?;
    let photo = (|| {
        let warm = Instant::now() + CAMERA_WARM_UP;
        while Instant::now() < warm.min(deadline) {
            stop_if_asked(deadline, cancel)?;
            std::thread::sleep(CAMERA_TICK);
        }
        let stream =
            InMemoryRandomAccessStream::new().map_err(|error| failed("take the photo", error))?;
        let jpeg = ImageEncodingProperties::CreateJpeg()
            .map_err(|error| failed("take the photo", error))?;
        let taken = capture
            .CapturePhotoToStreamAsync(&jpeg, &stream)
            .map_err(|error| camera_refused(&error))?;
        finish(&taken, deadline, cancel, |error| camera_refused(&error))?;
        let size = stream
            .Size()
            .map_err(|error| failed("read the photo", error))?;
        let length = u32::try_from(size)
            .ok()
            .filter(|length| (*length as usize) <= MAX_CAPTURE_BYTES)
            .ok_or_else(|| ToolError::LimitExceeded("the photo is too large".into()))?;
        let reader = stream
            .GetInputStreamAt(0)
            .and_then(|input| DataReader::CreateDataReader(&input))
            .map_err(|error| failed("read the photo", error))?;
        let loading = reader
            .LoadAsync(length)
            .map_err(|error| failed("read the photo", error))?;
        let loaded = finish(&loading, deadline, cancel, |error| {
            failed("read the photo", error)
        })?;
        let mut bytes = vec![0; loaded as usize];
        reader
            .ReadBytes(&mut bytes)
            .map_err(|error| failed("read the photo", error))?;
        Ok(bytes)
    })();
    // The camera's light goes off whatever happened.
    drop(capture.Close());
    photo
}

/// Windows' refusal of the camera: its privacy settings, another
/// application holding it, or another reason in Windows' words.
fn camera_refused(error: &windows::core::Error) -> ToolError {
    if error.code() == E_ACCESSDENIED {
        ToolError::AccessRefused(CAMERA_PERMISSION.into())
    } else if error.code() == MF_E_HW_MFT_FAILED_START_STREAMING {
        ToolError::UnsupportedResource(
            "The camera is in use by another application; close it and try again.".into(),
        )
    } else {
        ToolError::UnsupportedResource(format!(
            "Windows could not use the camera: {}",
            error.message()
        ))
    }
}

/// A `WinRT` operation the camera waits for.
trait Pending {
    type Output;
    fn status(&self) -> windows::core::Result<AsyncStatus>;
    fn results(&self) -> windows::core::Result<Self::Output>;
    fn stop(&self) -> windows::core::Result<()>;
}

impl Pending for IAsyncAction {
    type Output = ();
    fn status(&self) -> windows::core::Result<AsyncStatus> {
        self.Status()
    }
    fn results(&self) -> windows::core::Result<()> {
        self.GetResults()
    }
    fn stop(&self) -> windows::core::Result<()> {
        self.Cancel()
    }
}

impl<T: RuntimeType + 'static> Pending for IAsyncOperation<T> {
    type Output = T;
    fn status(&self) -> windows::core::Result<AsyncStatus> {
        self.Status()
    }
    fn results(&self) -> windows::core::Result<T> {
        self.GetResults()
    }
    fn stop(&self) -> windows::core::Result<()> {
        self.Cancel()
    }
}

/// The result of `pending` when it ends, or the cancellation or the deadline
/// first, which cancel it.
fn finish<P: Pending>(
    pending: &P,
    deadline: Instant,
    cancel: &CancellationToken,
    refused: impl Fn(windows::core::Error) -> ToolError,
) -> Result<P::Output, ToolError> {
    loop {
        if pending.status().map_err(&refused)? != AsyncStatus::Started {
            return pending.results().map_err(refused);
        }
        if let Err(stopped) = stop_if_asked(deadline, cancel) {
            drop(pending.stop());
            return Err(stopped);
        }
        std::thread::sleep(CAMERA_TICK);
    }
}

fn stop_if_asked(deadline: Instant, cancel: &CancellationToken) -> Result<(), ToolError> {
    if cancel.is_cancelled() {
        Err(ToolError::Cancelled)
    } else if Instant::now() >= deadline {
        Err(ToolError::LimitExceeded(
            "the camera did not deliver a photo before the deadline".into(),
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crop_keeps_the_visible_part() {
        // 3x2 pixels, each byte its pixel's index.
        let pixels: Vec<u8> = (0_u8..6).flat_map(|index| [index; 4]).collect();
        let crop = Crop {
            left: 1,
            top: 0,
            right: 3,
            bottom: 1,
        };
        let (width, height, kept) = crop.apply(3, &pixels);
        assert_eq!((width, height), (2, 1));
        assert_eq!(kept, [1, 1, 1, 1, 2, 2, 2, 2]);
    }
}
