# Desktop assistance

Simple tools for an assistant working beside a person on their computer. The
person drives; each tool does one thing when asked: look at the screen, read or
fill the clipboard, paste where the person clicked, open an application or a web
page. They differ from the [computer use](../crates/roomkit-tools-computer-use/README.md)
tools, where the agent operates a window itself in several steps through Cua
Driver: these need no driver and suit a voice assistant.

| Tool | What it does |
| --- | --- |
| `screen_capture` | Captures the frontmost window that is not the host's own, or the whole main display with `{"target": "screen"}`. The PNG goes to a vision-capable model |
| `clipboard_read` | Reads the text the person copied |
| `clipboard_write` | Puts text on the clipboard for the person to paste |
| `clipboard_paste` | Puts text on the clipboard and presses the paste shortcut in the focused window |
| `app_list` | Lists the installed applications, by the names `app_open` accepts |
| `app_open` | Opens an application by name, an `http`, `https` or `mailto` URL in its default application, or a URL in a named application |

A typical exchange: "can you read this post and explain it?" (`screen_capture`),
"help me answer, a bit more formal", then the person clicks the reply field and
says "paste" (`clipboard_paste`). Or "open Chrome" (`app_open`).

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
    ScreenCapture, ScreenCaptureTool,
)

desktop = LocalDesktop()  # Omitted limits use the defaults below.
if desktop.is_available():
    tools = [
        ScreenCapture(ScreenCaptureTool(desktop)),
        ClipboardPaste(ClipboardPasteTool(desktop)),
        AppOpen(AppOpenTool(desktop)),
    ]
```

Each tool is chosen on its own: give an agent `clipboard_paste` without
`screen_capture` and it can paste but not look. `ScreenCapture` answers RoomKit
a text part and an image part; the call's structured content carries the
capture's data without the image. The other adapters answer text.

Without RoomKit, `await ScreenCaptureTool(desktop).call({})` returns the
`{"data", "text"}` envelope; `data["image"]` holds the PNG as base64.

`is_available()` says whether the host runs in a session the local desktop
supports, without starting a program or reading anything. A host can subclass
`DesktopBackend` for another desktop, a remote session for example: each action
it does not implement reports `UnsupportedResourceError`.

## Rust

The `roomkit-tools-desktop` crate has the same tools, `LocalDesktop` and the
`DesktopBackend` trait. The RoomKit Rust adapter provides `ScreenCapture`,
`ClipboardRead`, `ClipboardWrite`, `ClipboardPaste`, `AppList` and `AppOpen` with
its `desktop` feature.

## The local desktop

`LocalDesktop` runs the system's own helper programs, with the host's
environment:

| Desktop | Programs |
| --- | --- |
| macOS | `pbcopy`, `pbpaste`, `osascript`, `screencapture` and `open`, all part of the system |
| Linux, X11 | `xclip`, `xdotool`, `xprop`, `maim` or ImageMagick's `import` |
| Linux, Wayland (wlroots compositors: Sway, Hyprland) | `wl-copy` and `wl-paste` (wl-clipboard), `wtype`, `grim` |
| Linux, applications and URLs | `gtk-launch` or `gio`, and `xdg-open`; applications are the visible entries of the XDG `applications` folders |

A missing program is reported by name with the package that provides it. Not
supported yet: Windows; on GNOME and KDE Wayland sessions, the paste keystroke
and the capture, which need the desktop portals; the focused window on Wayland
(capture `"screen"` there).

### macOS permissions

macOS gives them to the host application, or to the terminal that started it:

- `screen_capture` needs **Screen & System Audio Recording**. Without it, the
  call asks macOS to show its request once and is refused with
  `AccessRefusedError`, naming the setting. The application is restarted after
  the permission is given.
- `clipboard_paste` needs **Accessibility**, and **Automation** of System Events
  for its Command-V keystroke. A refused keystroke is an `AccessRefusedError`
  that says the text is on the clipboard, so the person can paste it.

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
| `max_text_bytes`: clipboard text read or written | 100,000 bytes |
| `max_edge`: longest side of a prepared capture, never enlarged | 1,568 pixels |
| `max_image_bytes`: encoded PNG of a capture | 4 MiB; a larger one is made again three quarters as large until it fits |
| `timeout_ms`: each call, helper programs included | 10 seconds, at most one hour |

A clipboard text over the limit is cut at a character boundary and reported with
`truncated`. A listing returns at most 1,000 applications. A capture reports its
original and prepared sizes, and whether it was resized; its alpha channel is
dropped.

[Documentation index](README.md)
