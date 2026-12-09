# roomkit-tools-desktop

Simple desktop assistance for an agent working beside a person. The person
drives; each tool does one thing when asked:

| Tool | What it does |
| --- | --- |
| `screen_capture` | Captures the frontmost window that is not the host's own, or the whole main display with `"target": "screen"`, as a PNG for a vision-capable model |
| `clipboard_read` | Reads the text the person copied |
| `clipboard_write` | Puts text on the clipboard for the person to paste |
| `clipboard_paste` | Puts text on the clipboard and presses the paste shortcut in the focused window |
| `app_list` | Lists the installed applications |
| `app_open` | Opens an application by name (`"Chrome"` finds Google Chrome), an `http`, `https` or `mailto` URL in its default application, or a URL in a named application |

A typical exchange: the person asks the assistant to look at a post and explain
it (`screen_capture`), they write a reply together, the person clicks the reply
field and says "paste" (`clipboard_paste`).

## Privacy is the person's responsibility

These tools do not filter what they see or copy. A capture shows whatever is on
screen, and the clipboard can hold anything, a password included. The person
keeps secrets off the screen and out of the clipboard before asking the
assistant to look or read. Hosts that need more choose which tools to enable.

## The local desktop

`LocalDesktop` uses the session the host runs in, through the system's own
helper programs, started with the host's environment:

| Desktop | Programs |
| --- | --- |
| macOS | `pbcopy`, `pbpaste`, `osascript`, `screencapture` and `open`, all part of the system |
| Linux, X11 | `xclip`, `xdotool`, `xprop`, `maim` or ImageMagick's `import` |
| Linux, Wayland (wlroots: Sway, Hyprland) | `wl-copy` and `wl-paste` (wl-clipboard), `wtype`, `grim` |
| Linux, to open applications and URLs | `gtk-launch` or `gio`, and `xdg-open` |

A missing program is reported by name with the package that provides it.
Windows, the GNOME and KDE Wayland sessions' paste and capture (through the
desktop portals) and the focused window on Wayland are not supported yet.

macOS asks for two permissions, given to the host application (or the terminal
that started it): Screen & System Audio Recording for `screen_capture`, and
Accessibility with Automation of System Events for the keystroke of
`clipboard_paste`. A capture without the permission asks macOS to show its
request once and reports the refusal. When the paste keystroke is refused or
times out, the text is still on the clipboard and the error says so; a timed-out
paste is not retried, since the keystroke may have landed.

On X11, a terminal (recognized by its window class) gets Ctrl+Shift+V and other
windows Ctrl+V. macOS gets Command-V.

## Limits

`DesktopLimits` sets the host's bounds: clipboard text up to 100,000 bytes, read
or written; captures reduced to a 1,568-pixel edge and a 4 MiB PNG (an image over
the budget is made again three quarters as large until it fits); and a
10-second deadline for each call, its helper programs included. A listing returns
at most 1,000 applications.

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
