# Desktop assistance

Simple tools for an assistant working beside a person on their computer. The
person drives; each tool does one thing when asked: look at the screen, read or
fill the clipboard, paste where the person clicked, read the selection, name the
window in front, set the volume, press a media key, start a timer, open an
application or a web page. They differ from the [computer use](../crates/roomkit-tools-computer-use/README.md)
tools, where the agent operates a window itself in several steps through Cua
Driver: these need no driver and suit a voice assistant.

| Tool | What it does |
| --- | --- |
| `screen_capture` | Captures the frontmost window that is not the host's own, or the whole main display with `{"target": "screen"}`. The PNG goes to a vision-capable model |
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
(`app_open`).

## Privacy is the person's responsibility

These tools do not filter what they see or copy. A capture shows whatever is on
screen and the clipboard can hold anything, a password included. Before asking
the assistant to look or read, the person keeps secrets off the screen and out
of the clipboard. A host chooses which tools it enables; there is no further
protection.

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
`screen_capture` and it can paste but not look. `ScreenCapture` answers RoomKit
a text part and an image part; the call's structured content carries the
capture's data without the image. The other adapters answer text.

Without RoomKit, `await ScreenCaptureTool(desktop).call({})` returns the
`{"data", "text"}` envelope; `data["image"]` holds the PNG as base64.

Each tool's `is_available()` says whether the host's desktop serves that tool,
and `LocalDesktop.is_available()` whether it serves any; neither starts a
program or reads anything. A host can subclass `DesktopBackend` for another
desktop, a remote session for example: `supports(name)` says which tools it
serves, and each action it does not implement reports
`UnsupportedResourceError`.

## Rust

The `roomkit-tools-desktop` crate has the same tools, `LocalDesktop` and the
`DesktopBackend` trait. The RoomKit Rust adapter provides `ScreenCapture`,
`ClipboardRead`, `ClipboardWrite`, `ClipboardPaste`, `ActiveWindow`,
`SelectedText`, `AudioVolume`, `MediaControl`, `TimerStart`, `TimerList`,
`TimerCancel`, `AppList` and `AppOpen` with its `desktop` feature. `LocalDesktop::with_timer_shortcut` names
the timer shortcut.

## The local desktop

What `LocalDesktop` serves depends on the system and the desktop, found from
the build target and the environment (`WAYLAND_DISPLAY`, `DISPLAY`,
`XDG_CURRENT_DESKTOP`):

| Platform | Tools served |
| --- | --- |
| macOS, Linux X11 | All |
| Linux Wayland, wlroots compositors (Sway, Hyprland) | All but `active_window`, since Wayland shows no application the other windows; `screen_capture` takes `"screen"` only |
| Linux Wayland, GNOME or KDE Plasma | All but `active_window`, `clipboard_paste` and `screen_capture`, which need the desktop portals (not yet) |
| Linux without a graphical session | `audio_volume` and `media_control` |
| Windows and other systems | None yet |

A call to a tool the platform does not serve is refused with
`UnsupportedResourceError` naming the platform ("clipboard_paste is not
supported on GNOME under Wayland yet ...") before any program runs.

Each call runs the system's own helper programs, with the host's environment:

| Desktop | Programs |
| --- | --- |
| macOS | `pbcopy`, `pbpaste`, `osascript`, `screencapture` and `open`, all part of the system |
| Linux, X11 | `xclip`, `xdotool`, `xprop`, `maim` or ImageMagick's `import` |
| Linux, Wayland (wlroots compositors: Sway, Hyprland) | `wl-copy` and `wl-paste` (wl-clipboard), `wtype`, `grim` |
| Linux, applications and URLs | `gtk-launch` or `gio`, and `xdg-open`; applications are the visible entries of the XDG `applications` folders |
| Linux, sound and media | `wpctl` (WirePlumber, `PipeWire`) or `pactl` (PulseAudio), and `playerctl` |
| Linux, timers | `notify-send` (libnotify), checked when the timer starts |
| macOS, timers | `shortcuts` with the person's shortcut; otherwise `osascript` for the notification |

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
- `active_window` needs nothing. Without Screen Recording, the window's title
  comes from System Events; a browser's address comes from the browser itself
  (Chrome, Edge, Brave, Vivaldi, Arc, Safari), and macOS may first ask the
  person to allow each. Refused or unanswered before the deadline, they are
  left out of the result.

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
named there. To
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
  once. On macOS the notification comes from Script Editor, whose notifications
  must be allowed in System Settings > Notifications.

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

### Volume and media keys

`audio_volume` reads the default output's volume and mute, after changing them
when `level` or `muted` is given; a boosted output reads 100. An output without
volume control (some HDMI and digital outputs on macOS) is reported as such.
`media_control` presses the system media key on macOS, so it reaches whichever
application plays, a web page included; on Linux, `playerctl` sends it to the
player in use and reports when none runs.

### Paste

The text goes on the clipboard first, then the shortcut is pressed: Command-V on
macOS, Ctrl+V on Linux, Ctrl+Shift+V in an X11 terminal (recognized by its
window class). If the keystroke fails or is not confirmed before the deadline,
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
| `max_edge`: longest side of a prepared capture, never enlarged | 1,568 pixels |
| `max_image_bytes`: encoded PNG of a capture | 4 MiB; a larger one is made again three quarters as large until it fits |
| `timeout_ms`: each call, helper programs included | 10 seconds, at most one hour |

A clipboard or selected text over the limit is cut at a character boundary and
reported with `truncated`. A listing returns at most 1,000 applications. A capture reports its
original and prepared sizes, and whether it was resized; its alpha channel is
dropped.

[Documentation index](README.md)
