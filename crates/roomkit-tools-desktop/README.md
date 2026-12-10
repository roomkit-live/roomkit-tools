# roomkit-tools-desktop

Simple desktop assistance for an agent working beside a person. The person
drives; each tool does one thing when asked:

| Tool | What it does |
| --- | --- |
| `screen_capture` | Captures the frontmost window that is not the host's own, or the whole main display with `"target": "screen"`, as a PNG for a vision-capable model |
| `camera_list` | Lists the cameras, the default one first, without turning one on |
| `camera_capture` | Takes a photo with the default camera or a named one, as a JPEG for a vision-capable model |
| `clipboard_read` | Reads the text the person copied |
| `clipboard_write` | Puts text on the clipboard for the person to paste |
| `clipboard_paste` | Puts text on the clipboard and presses the paste shortcut in the focused window |
| `active_window` | Names the application and window in front, and for a browser the address of the page, without capturing the screen |
| `selected_text` | Reads the text the person selected |
| `audio_volume` | Reads the output volume (0 to 100) and the mute, or changes them |
| `media_control` | Presses a media key: `play_pause`, `next` or `previous` |
| `timer_start` | Starts a timer of some seconds, with an optional label, in the Clock app (macOS, through the person's shortcut) or in the host with a notification at the end |
| `timer_list` | Lists the timers the host runs, with the time each has left |
| `timer_cancel` | Cancels a timer the host runs, by its number, which may be omitted when only one runs |
| `app_list` | Lists the installed applications |
| `app_open` | Opens an application by name (`"Chrome"` finds Google Chrome), an `http`, `https` or `mailto` URL in its default application, or a URL in a named application |

A typical exchange: the person asks the assistant to look at a post and explain
it (`screen_capture`), they write a reply together, the person clicks the reply
field and says "paste" (`clipboard_paste`). Or the person selects a paragraph,
asks to make it more polite (`selected_text`) and to paste the result over it.

## Privacy is the person's responsibility

These tools do not filter what they see or copy. A capture shows whatever is on
screen, a photo whatever is before the camera, and the clipboard can hold
anything, a password included. The person
keeps secrets off the screen and out of the clipboard before asking the
assistant to look or read. Hosts that need more choose which tools to enable.

## The local desktop

`LocalDesktop` serves what the host's system and desktop allow. It finds them
from the build target and the environment (`WAYLAND_DISPLAY`, `DISPLAY`,
`XDG_CURRENT_DESKTOP`), without starting a program:

| Platform | Tools served |
| --- | --- |
| macOS, Windows, Linux X11 | All |
| Linux Wayland, wlroots compositors (Sway, Hyprland) | All but `active_window`: Wayland shows no application the other windows |
| Linux Wayland, GNOME or KDE Plasma | All but `active_window`; `clipboard_paste` and `screen_capture` (the whole screen) through the desktop portals, which ask the person |
| Linux without a graphical session | `camera_list`, `camera_capture`, `audio_volume` and `media_control` |
| Other systems | None |

Each tool's `is_available()` answers for its own tool, so a host offers the
model only what works; `DesktopBackend::supports` answers by tool name. A tool
the platform does not serve reports an unsupported resource that names the
platform, before any program runs.

Each call runs the system's own helper programs, with the host's environment:

| Desktop | Programs |
| --- | --- |
| macOS | `pbcopy`, `pbpaste`, `osascript`, `screencapture` and `open`, all part of the system |
| Linux, X11 | `xclip`, `xdotool`, `xprop`, `maim` or ImageMagick's `import` |
| Linux, Wayland (wlroots: Sway, Hyprland) | `wl-copy` and `wl-paste` (wl-clipboard), `wtype`, `grim` |
| Linux, applications and URLs | `gtk-launch` or `gio`, and `xdg-open` |
| Linux, sound and media | `wpctl` (WirePlumber) or `pactl` (PulseAudio), and `playerctl` |
| Linux, timers | `notify-send` (libnotify) |
| Linux, cameras | `/sys/class/video4linux` for the list, `ffmpeg` for the photo |
| macOS, timers | `shortcuts` with the person's shortcut, or `osascript` for the notification |
| macOS, cameras | AVFoundation itself |
| Linux, GNOME or KDE under Wayland | The `RemoteDesktop` and `Screenshot` portals over the session bus |
| Windows | Win32 itself, `WinRT` for the cameras, and `powershell.exe` to list the Start menu |

A missing program is reported by name with the package that provides it.

On GNOME and KDE under Wayland, the first paste asks the person to allow remote
interaction; a restore token, kept readable by its owner only under
`$XDG_STATE_HOME/roomkit-tools`, skips the question afterwards. The person has a
minute to answer; a question left unanswered is taken off the screen.

On Windows the tools call Win32 in the person's session. The crate's only
unsafe modules are `win32` and `avf`, AVFoundation on macOS, neither of which
has a safe interface. A keystroke to a window running as administrator, or
while the session is locked, is refused and reported, with the text left on
the clipboard.

A photo runs the camera for one to three seconds, for its exposure to settle,
then stops it; the photo is turned upright, stripped of its metadata and encoded as
JPEG. The camera is named by its id, its name, or a part of its name only one
camera has. The first photo asks the person to allow the camera where the
system does: macOS waits for the answer until the deadline, and Windows reports
its privacy setting when desktop applications may not use the camera. On Linux
the user needs access to `/dev/video*`.

macOS gives its permissions to the host application, or to the terminal that
started it:

- Screen & System Audio Recording for `screen_capture`. A capture without it
  asks macOS to show its request once and reports the refusal.
- Camera for `camera_capture`, asked at the first photo; an application bundle
  declares `NSCameraUsageDescription` in its `Info.plist`.
- Accessibility, with Automation of System Events, for the keystrokes of
  `clipboard_paste` and `selected_text`, and Accessibility for the keys of
  `media_control`.
- For `active_window`, nothing: without Screen Recording, the window's title
  comes from System Events, and a browser's address from the browser itself
  (Chrome, Edge, Brave, Arc, Safari, ...), each of which macOS may first ask the
  person to allow. Refused, they are left out.

When the paste keystroke is refused or times out, the text is still on the
clipboard and the error says so; a timed-out paste is not retried, since the
keystroke may have landed.

A timer runs in the Clock app on macOS when the host names the person's
shortcut that starts one (`LocalDesktop::with_timer_shortcut`, see the desktop
guide). Otherwise the desktop runs it, as long as it is not dropped, and shows a
notification when it ends; at most 20 run at once. Those timers are numbered,
listed by `timer_list` and cancelled by `timer_cancel`; a Clock timer is
neither, the person sees and stops it in Clock.

`selected_text` reads the selection through Accessibility on macOS. Where an
application does not expose it, it presses Command-C and reads the clipboard,
which then holds the selection: the result says so with `copied`, and names the
application read. On Linux it reads the primary selection, which needs no copy.
On Windows it reads it through UI Automation, and presses Ctrl+C where the
application does not offer it, but never in a terminal, where Ctrl+C
interrupts the program.

On X11, a terminal (recognized by its window class) gets Ctrl+Shift+V and other
windows Ctrl+V. macOS gets Command-V; Windows Ctrl+V, and Shift+Insert in a
terminal.

`active_window` and a window capture skip the host's own window, on macOS,
Windows and X11: when the person clicked the assistant to talk, they name or
capture the window below it.

## Limits

`DesktopLimits` sets the host's bounds: clipboard and selected text up to
100,000 bytes, read or written; captures and photos reduced to a 1,568-pixel
edge and 4 MiB, a PNG for a capture and a JPEG for a photo (an image over the
budget is made again three quarters as large until it fits); and a 10-second
deadline for each call, its helper programs included. A listing returns at most
1,000 applications and 64 cameras.

```rust,no_run
use std::sync::Arc;
use roomkit_tools_desktop::{
    ClipboardPasteInput, ClipboardPasteTool, DesktopBackend, LocalDesktop, ScreenCaptureInput,
    ScreenCaptureTool,
};
use tokio_util::sync::CancellationToken;

# async fn example() -> Result<(), roomkit_tools_core::ToolError> {
let desktop: Arc<dyn DesktopBackend> = Arc::new(LocalDesktop::new());
if !desktop.is_available() {
    return Ok(());
}
let cancel = CancellationToken::new();
let capture = ScreenCaptureTool::new(Arc::clone(&desktop))
    .call(ScreenCaptureInput::default(), &cancel)
    .await?;
println!("{}", capture.text);
ClipboardPasteTool::new(desktop)
    .call(ClipboardPasteInput { text: "Thanks for sharing!".into() }, &cancel)
    .await?;
# Ok(())
# }
```

Hosts can implement `DesktopBackend` for another desktop, a remote session for
example; each action it does not implement reports an unsupported resource.
