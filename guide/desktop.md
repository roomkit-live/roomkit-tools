# Desktop assistance

Simple tools for an assistant working beside a person on their computer. The
person drives; each tool does one thing when asked: look at the screen, take a
photo with a camera, read or fill the clipboard, paste where the person
clicked, read the selection, name the window in front, set the volume, press a
media key, start a timer, open an application or a web page. They differ from the [computer use](../crates/roomkit-tools-computer-use/README.md)
tools, which keep a window handle across several calls. For those tools,
choose `NativeDriver` for macOS or `CuaDriver` for a local or remote desktop.
Native input requires a window selected by the host with `enable_control`
and a fresh inspection. The [actions demo](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/native/roomkit_native_actions.py)
creates a temporary form, fills it, checks the visible result and closes it.
The [voice example](../crates/roomkit-tools-computer-use/README.md#ask-for-roomkit-live-in-french)
uses a separate Chrome profile and the same Rust cursor events to show
which link the agent selects.

| Tool | What it does |
| --- | --- |
| `screen_capture` | Captures the frontmost window that is not the host's own, or the whole main display with `{"target": "screen"}`. The PNG goes to a vision-capable model |
| `camera_list` | Lists the cameras, the default one first, by the names `camera_capture` accepts. It turns no camera on |
| `camera_capture` | Takes a photo with the default camera, or one named: `{"camera": "FaceTime"}`. The JPEG goes to a vision-capable model |
| `clipboard_read` | Reads the text the person copied |
| `clipboard_write` | Puts text on the clipboard for the person to paste |
| `clipboard_paste` | Puts text on the clipboard and presses the paste shortcut in the focused window |
| `active_window` | Names the application and window in front, not the host's own, and for a browser the address of the page, without capturing the screen |
| `selected_text` | Reads the text the person selected |
| `audio_volume` | Reads the output volume (0 to 100) and the mute, or changes them: `{"level": 30}`, `{"muted": true}` |
| `media_control` | Presses a media key for the player in use: `play_pause`, `next` or `previous` |
| `timer_start` | Starts a timer: `{"seconds": 300, "label": "pasta"}`. In the Clock app on macOS through the person's shortcut, otherwise in the host, which shows a notification at the end |
| `timer_list` | Lists the timers the host runs, with their numbers and the time each has left |
| `timer_cancel` | Cancels a timer the host runs: `{"id": 2}`, or `{}` when only one runs |
| `app_list` | Lists the installed applications, by the names `app_open` accepts |
| `app_open` | Opens an application by name, an `http`, `https` or `mailto` URL in its default application, or a URL in a named application |

A typical exchange: "can you read this post and explain it?" (`screen_capture`),
"help me answer, a bit more formal", then the person clicks the reply field and
says "paste" (`clipboard_paste`). Or "make the sentence I selected more polite"
(`selected_text`, then `clipboard_paste` over the selection), "what page am I
on?" (`active_window`), "lower the sound" (`audio_volume`), "next song"
(`media_control`), "a 5-minute timer for the pasta" (`timer_start`), "how long
is left?" (`timer_list`), "cancel the timer" (`timer_cancel`), "open Chrome"
(`app_open`), "look at what I'm holding up" (`camera_capture`), "which cameras
do I have?" (`camera_list`).

## Privacy is the person's responsibility

These tools do not filter what they see or copy. A capture shows whatever is on
screen, a photo whatever is before the camera, and the clipboard can hold
anything, a password included. Before asking the assistant to look or read, the
person keeps secrets off the screen and out of the clipboard. A host chooses
which tools it enables; there is no further protection. The camera's light
shows while a photo is taken.

## Python

```python
from roomkit_tools import (
    AppOpen, AppOpenTool, ClipboardPaste, ClipboardPasteTool, LocalDesktop,
    ScreenCapture, ScreenCaptureTool, SelectedText, SelectedTextTool,
)

desktop = LocalDesktop()  # Omitted limits use the defaults below.
wanted = [
    (ScreenCapture, ScreenCaptureTool(desktop)),
    (ClipboardPaste, ClipboardPasteTool(desktop)),
    (SelectedText, SelectedTextTool(desktop)),
    (AppOpen, AppOpenTool(desktop)),
]
# Offer the model only what this system and desktop serve.
tools = [adapter(tool) for adapter, tool in wanted if tool.is_available()]
```

Each tool is chosen on its own: give an agent `clipboard_paste` without
`screen_capture` and it can paste but not look, or `camera_capture` without
`screen_capture` and it sees through the camera but not the screen.
`ScreenCapture` and `CameraCapture` answer RoomKit a text part and an image
part; the call's structured content carries the capture's or the photo's data
without the image. The other adapters answer text.

Without RoomKit, `await ScreenCaptureTool(desktop).call({})` returns the
`{"data", "text"}` envelope; `data["image"]` holds the PNG as base64, and the
JPEG for `CameraCaptureTool`.

Each tool's `is_available()` says whether the host's desktop serves that tool,
and `LocalDesktop.is_available()` whether it serves any; neither starts a
program or reads anything. A host can subclass `DesktopBackend` for another
desktop, a remote session for example: `supports(name)` says which tools it
serves, and each action it does not implement reports
`UnsupportedResourceError`.

## Describing an image in Python

Use `roomkit_tools.roomkit.vision` when the conversation should receive text
and a separate vision provider should receive the pixels. The desktop
`CameraCapture` and `ScreenCapture` adapters send image parts to the chat
model. Choose one path per use case. These description adapters are available
in Python. The Rust desktop tools keep their existing image results.

From a checkout, install the packages for the devices you intend to use.

```sh
python -m pip install '.[roomkit]' 'roomkit[local-video,screen-capture]'
```

```python
from roomkit_tools.roomkit.vision import (
    DescribeScreenTool,
    DescribeWebcamTool,
    ListWebcamsTool,
)


def describe_tools(vision):
    return [
        DescribeScreenTool(vision, monitor=2),
        DescribeWebcamTool(vision, device=0),
        ListWebcamsTool(),
    ]
```

Pass the list to `AIChannel(tools=...)`. The application chooses a RoomKit
`VisionProvider` and closes it after the channel stops. Each question takes
a new frame. Screen capture uses MSS monitor indices. Camera capture uses
OpenCV device numbers and discards five initial frames by default.
`ListWebcamsTool` opens devices briefly to read their resolutions. Prefer
`CameraList` if listing names without opening any camera is important.

`DescribeWebcamTool` saves nothing by default. Set `save_dir` in the host
only if you intend to keep every capture. Each call gets a separate JPEG.
The model can choose the device and query, never a path. For programmatic
access, use `capture_webcam_frame`, `capture_screen_frame`, `list_webcams`
and `save_frame` from the same module.

### Optional keyboard and mouse control

Install `roomkit[screen-input,screen-capture]` only on hosts that allow
desktop input. A host can pass `ScreenInputTools(vision=vision, monitor=2)`
to a RoomKit channel separately from the description tools. It exposes
`type_text`, `press_key` and `scroll`, and adds `click_element` when given
a vision provider. The click uses a visual description and the selected
monitor's position in the desktop. PyAutoGUI must support the target
display and session. Its corner failsafe stays under host control.

Screen text can mislead a model. Limit the tools you offer, require approval
for actions and verify the result of a click. For a window selected by the
host and an inspected accessibility row, use `ComputerAct` instead.

## Rust

The `roomkit-tools-desktop` crate has the same tools, `LocalDesktop` and the
`DesktopBackend` trait. The RoomKit Rust adapter provides `ScreenCapture`,
`CameraList`, `CameraCapture`, `ClipboardRead`, `ClipboardWrite`,
`ClipboardPaste`, `ActiveWindow`, `SelectedText`, `AudioVolume`,
`MediaControl`, `TimerStart`, `TimerList`, `TimerCancel`, `AppList` and
`AppOpen` with its `desktop` feature. `LocalDesktop::with_timer_shortcut` names
the timer shortcut.

## The local desktop

What `LocalDesktop` serves depends on the system and the desktop, found from
the build target and the environment (`WAYLAND_DISPLAY`, `DISPLAY`,
`XDG_CURRENT_DESKTOP`):

| Platform | Tools served |
| --- | --- |
| macOS, Windows, Linux X11 | All |
| Linux Wayland, wlroots compositors (Sway, Hyprland) | All but `active_window`, since Wayland shows no application the other windows; `screen_capture` takes `"screen"` only |
| Linux Wayland, GNOME or KDE Plasma | All but `active_window`; `clipboard_paste` and `screen_capture` (`"screen"` only) go through the desktop portals, which ask the person |
| Linux without a graphical session | `camera_list`, `camera_capture`, `audio_volume` and `media_control` |
| Other systems | None |

A call to a tool the platform does not serve is refused with
`UnsupportedResourceError` naming the platform ("active_window is not supported
under Wayland ...") before any program runs.

Each call runs the system's own helper programs, with the host's environment:

| Desktop | Programs |
| --- | --- |
| macOS | `pbcopy`, `pbpaste`, `osascript`, `screencapture` and `open`, all part of the system |
| Linux, X11 | `xclip`, `xdotool`, `xprop`, `maim` or ImageMagick's `import` |
| Linux, Wayland (wlroots compositors: Sway, Hyprland) | `wl-copy` and `wl-paste` (wl-clipboard), `wtype`, `grim` |
| Linux, applications and URLs | `gtk-launch` or `gio`, and `xdg-open`; applications are the visible entries of the XDG `applications` folders |
| Linux, sound and media | `wpctl` (WirePlumber, `PipeWire`) or `pactl` (PulseAudio), and `playerctl` |
| Linux, GNOME or KDE under Wayland | Besides wl-clipboard, the `RemoteDesktop` and `Screenshot` desktop portals over the session bus (xdg-desktop-portal-gnome or xdg-desktop-portal-kde) |
| Linux, timers | `notify-send` (libnotify), checked when the timer starts |
| Linux, cameras | The video devices of `/sys/class/video4linux` for the list; `ffmpeg` for the photo |
| macOS, timers | `shortcuts` with the person's shortcut; otherwise `osascript` for the notification |
| macOS, cameras | AVFoundation itself, no program |
| Windows | Win32 itself, `WinRT` for the cameras, and `powershell.exe` (`Get-StartApps`) to list the Start menu's applications |

A missing program is reported by name with the package that provides it.

### macOS permissions

macOS gives them to the host application, or to the terminal that started it:

- `screen_capture` needs **Screen & System Audio Recording**. Without it, the
  call asks macOS to show its request once and is refused with
  `AccessRefusedError`, naming the setting. The application is restarted after
  the permission is given.
- `clipboard_paste` needs **Accessibility**, and **Automation** of System Events
  for its Command-V keystroke. A refused keystroke is an `AccessRefusedError`
  that says the text is on the clipboard, so the person can paste it.
- `selected_text` needs the same, to read the selection or copy it.
- `media_control` needs **Accessibility** to press the media keys; without it
  the call is refused with `AccessRefusedError`.
- `camera_capture` needs **Camera**. The first photo asks the person to allow
  it, and the call waits for the answer until its deadline; refused (now or
  before), the call is an `AccessRefusedError` naming the setting, and
  unanswered before the deadline a `LimitExceededError` that says to try again
  once allowed. `camera_list` needs nothing. An application bundle that
  embeds these tools declares `NSCameraUsageDescription` in its `Info.plist`,
  or macOS stops it at the first photo; a program started from a terminal uses
  the terminal's.
- `active_window` needs nothing. Without Screen Recording, the window's title
  comes from System Events; a browser's address comes from the browser itself
  (Chrome, Edge, Brave, Vivaldi, Arc, Safari), and macOS may first ask the
  person to allow each. Refused or unanswered before the deadline, they are
  left out of the result.

### GNOME and KDE under Wayland

Their compositors let an application press keys or copy the screen only
through the desktop portals, which ask the person:

- `clipboard_paste` opens a remote interaction session to press Ctrl+V. The
  first time, the desktop asks the person to allow remote interaction; the
  answer comes with a restore token that skips the question next time, kept in
  `$XDG_STATE_HOME/roomkit-tools/remote-desktop-token` (or
  `~/.local/state/...`), readable by its owner only. The session closes after
  each paste, which turns the desktop's remote-control indicator off.
- `screen_capture` takes the whole screen (`"screen"`): the portal offers no
  way to copy one window without asking the person to pick it. GNOME asks to
  allow the first capture and keeps the answer; for applications outside a
  sandbox (not Flatpak or Snap), that one answer covers them all. The file the
  portal writes is removed once read.

The person has a minute to answer the desktop's question. Unanswered, the call
fails with `LimitExceededError`, which says the question went unanswered, and
the question is taken off the screen; declined, it is an `AccessRefusedError`.

### Windows

The tools call Win32 directly, in the person's session: a program started
outside it (a service, an SSH session) reaches no desktop, and a locked session
gives no screen.

- `clipboard_paste` presses Ctrl+V, or Shift+Insert in a terminal (the
  console, Windows Terminal, Git Bash, PuTTY, ...), where Ctrl+V may reach the
  program running. Windows refuses keystrokes to a window that
  runs as administrator above the host, and while the session is locked: the
  call is then an `AccessRefusedError` that says the text is on the clipboard.
- `selected_text` reads the selection through UI Automation where the
  application offers it, and presses Ctrl+C otherwise (`copied`), except in a
  terminal, where Ctrl+C would interrupt the program: there the call is refused
  and the person copies the text.
- `active_window` and `screen_capture` name the application by its product name
  ("Google Chrome"), without a page's address. A window under the assistant's
  own is still captured whole.
- `app_list` and `app_open` use the Start menu's applications, Store apps
  included; a URL opens in the default browser.
- Timer notifications come from Windows PowerShell and stay until dismissed.
- `camera_capture` needs **Let desktop apps access your camera** (Settings >
  Privacy & security > Camera); off, the call is an `AccessRefusedError` that
  names it. `camera_list` lists the cameras Windows enables, the first being
  the default.

### Selected text

On macOS, `selected_text` reads the focused element's selection through
Accessibility. Where an application does not expose it (often a web page), it
presses Command-C and reads the clipboard, which then holds the selection: the
result says so with `copied`, and the text for the model with
`copied_to_clipboard=true`. The result names the application read
(`application`), and when nothing is selected the model reads "No text is
selected in Notes." rather than a bare refusal. Some editors copy the current
line when nothing is selected. On Linux, it reads the primary selection, which
needs no copy and may belong to a window that lost the focus: no application is
named there. On Windows, see [Windows](#windows). To
replace the selection, the model calls `clipboard_paste` while it is still
selected.

### Timers

A timer runs in one of two places, said by `runs_in` in the result:

- `"system"`: in macOS's Clock app, when the host names the person's shortcut
  that starts a timer: `LocalDesktop(timer_shortcut="Minuteur")` in Python,
  `LocalDesktop::with_timer_shortcut("Minuteur")` in Rust. The timer shows in
  Clock and rings as Clock does, even if the host quits, and the person stops it
  there.
- `"host"`: everywhere else, and on macOS without a shortcut. The desktop runs
  the timer and shows a notification titled with its length (`⏱ 5:00`) and its
  label when it ends. It lasts as long as the `LocalDesktop`; at most 20 run at
  once. It counts by the wall clock: a timer that ended while the computer
  slept rings within five seconds of waking. On macOS the notification comes
  from Script Editor, whose notifications must be allowed in System Settings >
  Notifications.

A host timer has a number, given by `timer_start` (`id`). `timer_list` lists the
running ones with the time left ("1 (pasta): 4:12 left of 5:00");
`timer_cancel` cancels one by number, or the only one running without a number.
A timer that rang is listed no more. Clock timers are not listed nor cancelled
by these tools: the person sees and stops them in Clock, and the tools say so.

A timer lasts from 1 second to 24 hours; its label is one line of at most 100
characters.

The shortcut receives the length in seconds as text and starts the timer. To
create it in the Shortcuts app:

1. Create a shortcut named as the host says, for example "Minuteur".
2. Make it receive text: in its details, use it as a Quick Action, then set the
   input it receives to Text.
3. Add the Clock app's Start Timer action, with the Shortcut Input as its
   duration, in seconds.
4. Try it in Terminal: `echo 10 > /tmp/timer.txt; shortcuts run Minuteur
   --input-path /tmp/timer.txt` starts a 10-second timer in Clock.

A shortcut that is missing or fails is reported with its name and the reason
macOS gives, in the system's language.

### Cameras

`camera_list` names each camera as the system shows it ("FaceTime HD Camera",
"Logitech BRIO"), with an `id` and whether it is the default one. Listing
opens no camera. `camera_capture` takes the photo with the default camera, or
with the one named: by its id, its exact name (case ignored), or a part of its
name only one camera has. A name matching none or several is refused with the
candidates; two cameras of one name are told apart by their ids, which the
model reads in `camera_list`.

The camera runs for one to three seconds before the photo, for its exposure
to settle, then stops: its light goes off. The photo is turned upright, stripped
of its metadata (no place, no device) and encoded as JPEG within
`max_edge` and `max_image_bytes`; the result names the camera and gives the
original and prepared sizes.

- macOS: through AVFoundation, the built-in, Continuity and external cameras
  that are connected and not suspended (a closed laptop's); the default is the
  system's. The photo is a frame of the camera's video, kept a second after
  the first one, or later while the exposure and white balance still adjust
  (two and a half seconds at most). The frames come on a queue of the tool's
  own, so the host needs no main thread or run loop. See
  [macOS permissions](#macos-permissions).
- Windows: through `WinRT`'s `MediaCapture`. A camera another application
  holds is reported as in use.
- Linux: the cameras are the video devices of `/sys/class/video4linux`, the
  first node of each, the lowest number the default; `ffmpeg` takes the photo
  through V4L2, without a display. The user needs access to `/dev/video*`
  (the `video` group, or the seat's access the desktop gives); otherwise the
  call is an `AccessRefusedError`. Cameras that work only through libcamera or
  PipeWire (some recent laptops' MIPI cameras) are not supported.

### Volume and media keys

`audio_volume` reads the default output's volume and mute, after changing them
when `level` or `muted` is given; a boosted output reads 100. An output without
volume control (some HDMI and digital outputs on macOS) is reported as such.
`media_control` presses the system media key on macOS and Windows, so it
reaches whichever application plays, a web page included; on Linux, `playerctl`
sends it to the player in use and reports when none runs.

### Paste

The text goes on the clipboard first, then the shortcut is pressed: Command-V on
macOS, Ctrl+V on Windows and Linux (through the remote interaction portal on
GNOME and KDE under Wayland), Ctrl+Shift+V in an X11 terminal (recognized by
its window class) and Shift+Insert in a Windows terminal (recognized by its
program). If the keystroke fails or is not confirmed before the deadline,
the error says the text is still on the clipboard. A timed-out paste is not
retried, since the keystroke may have landed. The text goes where the keyboard
focus is: the person clicks there first.

### Names of applications

`app_open` accepts the exact name, case ignored (`"google chrome"`), or a part of
it that only one installed application contains (`"Chrome"`). A name matching
none or several is refused with the candidates, and the model can call
`app_list`.

## Limits

| `DesktopLimits` / `LocalDesktop` keyword | Default |
| --- | --- |
| `max_text_bytes`: clipboard or selected text read or written | 100,000 bytes |
| `max_edge`: longest side of a prepared capture or photo, never enlarged | 1,568 pixels |
| `max_image_bytes`: encoded PNG of a capture, or JPEG of a photo | 4 MiB; a larger one is made again three quarters as large until it fits |
| `timeout_ms`: each call, helper programs included | 10 seconds, at most one hour |

A clipboard or selected text over the limit is cut at a character boundary and
reported with `truncated`. A listing returns at most 1,000 applications and 64
cameras. A capture or a photo reports its original and prepared sizes, and
whether it was resized; a capture's alpha channel is dropped.

[Documentation index](README.md)
