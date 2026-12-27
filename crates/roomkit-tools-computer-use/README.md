# roomkit-tools-computer-use

The host selects a `ComputerBackend` and exposes individual tools. Both
backends use the same listing and inspection schemas in Rust and Python.

| Backend | Observation | Input |
| --- | --- | --- |
| `NativeDriver` | Local macOS windows, accessibility text and optional PNG | Off by default. Host can bind one window |
| `CuaDriver` | Cua Driver over stdio MCP, locally or in a Space | `computer_act` |

## Local macOS observations

Build from this checkout. The Rust implementation runs inside the host.
Constructing a driver and calling `is_available()` read no windows and
request no permission. Availability means the platform backend is present.
On other systems it returns false and native observations report an
unsupported resource. The driver never selects Cua automatically.

Share one driver between tools. The host can keep the window list private
and select one exact title before running an inspection.

```python
from roomkit_tools import NativeDriver, ComputerListWindowsTool, ComputerInspectWindowTool

async def observe(title):
    desktop = NativeDriver()
    listing = await ComputerListWindowsTool(desktop).call({})
    if not title.strip() or listing["data"]["truncated"]:
        raise ValueError("Need a title and a complete listing")
    (window,) = [w for w in listing["data"]["windows"] if w["title"] == title]
    return await ComputerInspectWindowTool(desktop).call({"window_id": window["window_id"]})
```

```rust,no_run
use roomkit_tools_computer_use::{
    ComputerBackend, ComputerInspectWindowTool, ComputerListWindowsTool, NativeDriver,
};
use std::sync::Arc;

let desktop: Arc<dyn ComputerBackend> = Arc::new(NativeDriver::new());
let listing = ComputerListWindowsTool::new(Arc::clone(&desktop));
let inspect = ComputerInspectWindowTool::new(desktop);
```

- `computer_list_windows` enumerates visible, normal-layer windows using
  CoreGraphics. Titles can be empty when macOS withholds them. Handles
  belong to this driver and its clones. A refresh retires missing handles.
  Treat them as transient. A changed process lifetime, a closed window
  or a target that moves during a read can require another listing.
- `computer_inspect_window` needs Accessibility permission for the host
  application or terminal. The backend matches a unique accessibility
  window by process and frame. Ambiguous matches fail. It omits secure
  text fields and protected subtrees before reading their labels or values.
  Results depend on the application's accessibility support. In Chromium
  browsers the driver also queries the application role to request the
  page tree. The renderer can populate it asynchronously, so a second
  inspection can reveal more than the first. Traversal stops at 1,024 nodes,
  depth 32 or 100,000 bytes and reports truncation.
  Accessible `AXWebArea` and `AXLink` rows can include an `origin=https://example.org`
  annotation before their quoted labels. This reports the HTTP(S) scheme,
  host and nondefault port from the accessibility URL. Page titles, link text
  and other ordinary labels may still contain URLs or sensitive data.
- `include_screenshot` defaults to false. On macOS 14 or later it asks
  [ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit/scscreenshotmanager)
  for that window only. Allow Screen Recording in System Settings under
  Privacy & Security for pixels and, when required, window titles. Capture
  uses the window's own pixel scale. The frame uses desktop points, possibly
  negative. Grid labels use the original image's top-left pixel coordinates.
  Captures are limited to 8,192 pixels per side, 16 megapixels and 4 MiB
  encoded PNG. A grid accepts up to 8 megapixels.
- Window titles, ordinary accessibility text and **unredacted pixels** may
  contain secrets. The native driver never captures the entire screen as a
  fallback. Only enable tools and image delivery for content the model may see.
- Each driver admits two blocking workers. Waiting for the bound window,
  delivering input and reading the window each have a 30-second deadline.

### Enable input for one local window

Only the host calls `enable_control`. Pass a handle from the same driver,
inspect **after** binding, then expose `computer_act` if the agent should
act. A second binding is refused. Use a new driver to change targets.
The binding limits input. Keep listing private and filter reads separately
when the agent may only see the chosen window.

```python
import re
from roomkit_tools import ComputerActTool

async def press_button(desktop, window_id, name):
    desktop.enable_control(window_id)
    try:
        target = {"window_id": window_id}
        state = await desktop.inspect_window(target)
        # Resolve the exact numbered row from the fresh tree, as in the demo.
        (row,) = re.findall(r'\[(\d+)\] AXButton "' + re.escape(name) + '"',
                            state["data"]["accessibility_tree"])
        return await ComputerActTool(desktop).call({
            **target, "action": {"type": "click_element", "row": int(row), "name": name},
            "observe": "tree",
        })
    finally:
        desktop.stop()
```

```rust,no_run
use roomkit_tools_computer_use::{ComputerActTool, ComputerInspectWindowTool, NativeDriver};
use std::sync::Arc;

fn tools(driver: &NativeDriver, listed_id: &str) -> Result<
    (ComputerInspectWindowTool, ComputerActTool), roomkit_tools_core::ToolError
> {
    driver.enable_control(listed_id)?;
    Ok((
        ComputerInspectWindowTool::new(Arc::new(driver.clone())),
        ComputerActTool::new(Arc::new(driver.clone())),
    ))
}
// Keep the original driver to call driver.stop() across all clones.
```

One inspection permits one action. Request `observe: "tree"` or
`observe: "screenshot"` to supply the next inspection in the receipt.
The driver serializes actions and inspections of the bound window. It checks
process lifetime, window identity and geometry again before input. It keeps
the last frame, pixel dimensions and a fingerprint of the tree. The app can
still change between checks. After any failure, inspect again.

| Action | Native macOS behavior |
| --- | --- |
| `click_element` | Recheck the tree, bracketed row and exact first label. Press the control via Accessibility or focus a named editable field. |
| `type_text` | Insert literal text into a focused accessible field without using the clipboard. Protected controls refuse text and key input. |
| `press_key` | Send an ANSI physical key or a named key such as `enter`, `backspace` or `left`. Supply modifiers separately, e.g. `["cmd", "shift"]`. |
| `click`, `drag`, `scroll` | Require a fresh capture. Use original top-left window pixels. Scroll takes `x`, `y`, `delta_x` and `delta_y` in lines from −100 to 100, with at least one nonzero delta. Positive deltas scroll left and up. |
| `focus_window` | Raise the bound window and verify foreground focus via Accessibility without moving it or sending a click. Omit `delivery_mode`. |
| `set_window_frame` | Send position and size in desktop points. Omit `delivery_mode`. Apps can constrain the result or accept only the move. |

Background delivery avoids explicitly raising the window. The app can raise
itself or ignore events. Use `delivery_mode: "foreground"` to request and
check focus. Keyboard and pointer events go to the target process. Pointer
events need the undocumented CoreGraphics symbol `CGEventSetWindowLocation`.
If unavailable, the driver refuses them. There is no global input fallback.

Some apps with embedded web views initially hide the focused control from
Accessibility. If foreground keyboard input finds no control and enhanced
accessibility is off, the driver requests it temporarily and polls for focus.
It restores the previous setting on exit. The control must belong to the
selected window and have no protected ancestor. Only the focus read is retried.

A host using an external input engine can call `NativeDriver.keyboard_target()`
after binding a window. In Rust pass a cancellation token. The check requires a
unique frame, a foreground window and a focused control with no protected
ancestor. It returns the local PID, numeric window ID and a text-entry flag.
Use them immediately inside the host. Never expose them to the model. This
check sends no input, invalidates any pending native action snapshot and
cannot prevent a subsequent focus change in another engine.

Foreground `type_text` sends printable text as Unicode keyboard events to
the bound process. The driver checks that the same field has focus before
each chunk. It checks the field locally against the edit expected from
the previous value and the UTF-16 selection. An effect of `text_observed`
means the value changed and matched that edit exactly. An unchanged value,
an unknown selection in a nonempty field or extra completion text can yield
`text_unconfirmed`. Inspect the screen before proceeding. The comparison
does not log field values or retry input.
Background input and literal text containing control characters still use
Accessibility so a newline in text cannot act as the Return key.

When an untitled popup covers another window of the same frontmost app,
the window list puts the unique keyboard-focused window first if
Accessibility can identify it. This keeps Chrome address-bar suggestions
from taking the place of their browser window.

Other receipts report `effect: "unverifiable"`. Verify the expected visible
change. If the follow-up read fails or the UI is still updating, repeat only
the read. Never blindly retry input. `stop()` permanently cancels queued and
active input for all clones. Reads remain available. Cancellation releases
held events at the next checkpoint. An OS call already underway can finish.
Actions and shortcuts can affect other windows, files or services through
the app. The binding does not sandbox the process.

### Run from the repository root

The first command opens a temporary calculator display using the Swift
toolchain. The model is scripted and local. The agent and window reads are
real. The host selects the sample before the agent receives a tool result.
Omit `--screenshot` for text only. The second command uses a window you
opened and accepts `--grid` for a labelled capture.

```sh
uv run --no-project --isolated --with '.[roomkit]' python ../roomkit-examples/python/desktop/native/roomkit_native_window.py --demo --screenshot
cargo run --manifest-path ../roomkit-examples/rust/tools/Cargo.toml --locked --features native --example native_window -- 'Calculator'
```

### Check text entry in Chrome

This optional macOS test brings a temporary Chrome profile to the front.
It checks a rejected edit, Unicode text and a single Return on a local
form. It needs Accessibility and permission to read window titles.

```sh
ROOMKIT_TEST_CHROME_INPUT=1 uv run --no-project --isolated --with . \
  python -m unittest discover -s tests/python -p test_native_computer.py -k NativeChromeInput
```

### Watch an agent use the form

Run this on macOS with Swift, Accessibility and permission to read window
titles. The host creates and selects a temporary form. It closes the form
on exit. No network model or credentials are needed.

```sh
uv run --no-project --isolated --with '.[roomkit]' python ../roomkit-examples/python/desktop/native/roomkit_native_actions.py --agent --pointer
```

- **`--agent`** runs a RoomKit `Agent` with a local rule-based provider.
  It reads a fresh order number from the accessibility tree, finds the field
  by label, types the number, submits once and checks the acceptance message.
  It stops if the order changes or verification fails. Omit this flag to
  exercise Unicode editing, Backspace, submission with Return and refusal of
  input to a protected field.
- **`--pointer`** adds scripted click, scroll, drag, resize and cancellation
  checks after either scenario. This part requires macOS 14+ and Screen
  Recording. The sample compares the cursor tip with actual pointer events
  within one desktop point. The last drag is interrupted with `stop()` and
  the sample checks that the button was released at the starting point.
- **`--no-cursor`** skips the visual cues and their pauses.

### Reuse the cursor in another host

The [visual cursor](../../guide/assets/native-cursor.gif) is a transparent
macOS panel separate from the target. Window-bound input leaves the
physical pointer under the user’s control. Both hosts call the same
[Rust controller](src/display.rs). Rust starts the embedded
[AppKit renderer](src/cursor.swift) and closes it at the end of the session.
The Python package calls the controller through PyO3.

```rust,no_run
use roomkit_tools_computer_use::{CursorStatus, NativeCursor};
use roomkit_tools_core::ToolError;

async fn show_status() -> Result<(), ToolError> {
    let cursor = NativeCursor::new();
    cursor.start().await?;
    let result = cursor.update(CursorStatus::Observing, Some("Finder"), true).await;
    cursor.close().await;
    result
}
```

```python
from roomkit_tools import CursorStatus, NativeCursor

async def show_status():
    cursor = NativeCursor()
    await cursor.start()
    try:
        await cursor.update(CursorStatus.Observing, "Finder", True)
    finally:
        await cursor.close()
```

To show pointer telemetry, pass the events from a driver to `cursor.draw`.
The [cursor helper](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/native/native_cursor.py) connects session
events to this API and can follow several drivers.

A Rust or Python host can draw its own overlay. The first call to
`driver.cursor_events()` enables the feed. Call it again to drain the shared
queue. It keeps at most 64 events across all driver clones and drops the oldest
on overflow. Use one consumer. No tool call exposes this feed to the model.

- `window` is the native window number, `frame` is `[left, top, width, height]`
  and `point` is `[x, y]` or null. Coordinates are global top-left desktop
  points, including negative display origins. Use the opaque `window_id`
  for tools.
- `action` identifies the action type. The `target` phase shows a resolved
  control center when available, a pointer destination or the window corner.
  A drag emits `move` and `release` as events are posted. The terminal
  `phase` can be `sent`, `blocked`, `failed` or `cancelled`. A refusal
  before native dispatch can produce no events.
- These are best-effort cues. The feed omits typed text, labels, titles,
  URLs and screenshots. Only the host can signal verification after checking
  the application's response. The renderer can lag behind the actual input.

### Move the physical mouse on macOS

The macOS `NativeScreen` session retains the latest complete JPEG locally.
Call `start`, read `frame` for a JPEG and its size, and record `sequence`
at dispatch. Await `fresh_frame` with that sequence to observe a later frame.
Call `close` when the session ends. Captures include notifications.

Use one `DesktopViews` per session. Call `clear` for a new sequence, then
`prepare(sequence, jpeg, width, height)` to get RGB24 pixels for vision.
Call `publish(sequence, dock, blocks)` once to get the bounded label list.
Pass the model's chosen id to `resolve(key, jpeg, dock)` with the latest
display and Dock. A Dock result carries a local target id. For a text hit,
pass the returned four pixel arguments to `NativeMouse.target`. Only the
mouse driver dispatches a gesture. Refresh after any stale reference.

To follow a known path, construct `ClickSequence::new(steps, views.sequence())`
before the first click. Supply one to eight named follow-ups such as
`[{"label":"Documents","clicks":1},{"label":"RBC","clicks":2}]`.
Publish a new view after every gesture. While `remaining()` is positive,
call `candidate` with the current view and the previous gesture receipt
(including `sent` and `application`). On `None`, wait for a new frame or try
`NativeMouse.label_target` for the exact pending label. Pass only a unique
native hit to `accept_accessible` with the label and application. For an OCR
hit, use the original reference path. Resolve the returned id and call `accept` with the view,
id and hit application. Send the returned click count through the driver.
Stop on any error or user interruption. Never replay a previous coordinate.

`NativeMouse` is a separate host capability in Rust and Python. It can
move the pointer and send single or double left clicks on the main display.
Window-bound `NativeDriver` actions never fall back to this path. Create
a mouse session only for an explicitly authorized, supervised workflow.
It needs Accessibility access. A change at the instant of dispatch can
still redirect a click.

- `dock_items()` returns an `axis` and visually ordered `items`. Each visible
  application has an `application` label, a `running` flag and a session-specific
  `target_id`. Other slots are null. Keep the handles private to the host.
- `label_target(label)` looks for one visible control in the front window
  by its primary accessibility label. It ignores case and repeated whitespace.
  In Apple Calculator, the driver also matches the printed keys `+`, `−`,
  `×`, `÷`, `%`, `=` and `AC` against the corresponding button identifiers,
  so the caller doesn't need the localized spoken names. The keyboard
  equivalents `-`, `*` and `/` work as labels too.
  In Finder icon view, file and folder images must expose a matching
  filename and file URL. A PDF can also be addressed by its full stem
  if the stem has no dots. A folder and a PDF matching the same label
  make that label ambiguous. Use the complete filename to select the PDF.
  It returns the application, a target handle and the control center in global
  desktop points. The center must hit the control or a child of it on the
  main display. Missing, duplicate or obscured matches and incomplete
  accessibility trees can prevent resolution. This call never moves the pointer.
- `target(x, y, width, height)` resolves a pixel in a complete image of the
  main display, measured from the top left, to an application and handle.
  Use the actual image dimensions after resizing.
- `perform(target_id, click)` moves the pointer and optionally clicks.
  Recheck the target and obtain approval before allowing a click. The driver
  checks the accessible element at the point before moving and after the
  hover. A receipt only confirms that the events were posted.
- `scroll(target_id, delta_x, delta_y)` moves the real pointer to the
  checked target and posts a wheel event. Use 1–100 lines in at least
  one direction. Positive deltas scroll left and up. No button is pressed.
- `double_click(target_id)` moves once and sends two down/up pairs with
  click counts 1 and 2. The driver checks the target again between pairs
  and respects the system double-click interval. A complete gesture returns
  `sent="mouse_double_click"`. If only the first pair was sent, the receipt
  reports `sent="mouse_click"` and an error. Check the updated screen before
  taking another action.
- `cursor_events()` enables or drains the bounded feed. Events use action
  `mouse` and global desktop points. After `move` events, a double-click
  emits `click` then `double_click`. `stop()` cancels this mouse session
  permanently. In Rust pass a cancellation token as the
  last argument to each async method.

### Integrate a supervised foreground desktop

The optional Rust [Cua adapter](../../adapters/cua/README.md) provides
typed gesture definitions, argument validation and embedded Cua Driver
delivery across the visible macOS desktop. Use it with the capture and
inspection APIs below. The host selects the driver explicitly.
The [foreground adapter](../../adapters/foreground/README.md) joins these pieces
behind one interface, with backends for Linux and Windows.

A Rust host that already owns an approval UI and a single input writer can
use `ForegroundInput` on macOS. It shares the driver's native mouse events,
keyboard mapping and Unicode handling. Pass the expected PID from
`ForegroundInput::foreground_pid()` and a callback that revalidates the
approved target. Foreground typing and shortcuts use the session keyboard
so macOS can route them to a focused panel above the active application.
Foreground shortcuts use a private Quartz event source and release
modifiers in reverse order before the next input.
The window-scoped tools retain process-directed delivery.

The callback can run more than once, including between clicks or text
chunks. An error can follow
partial delivery, so inspect the result before considering another action.
`PointerTravel` optionally interpolates the cursor before dispatch.

Use `ForegroundInput::RightClick` to request a context menu. Observe the
result before selecting a menu item. `ForegroundInput::LongPress` holds the
primary button at a single point for 650 ms. For a responsive event loop,
use `begin` instead of blocking in `send`. When it returns a `PointerHold`,
poll the guard each frame until it completes. Keep the writer reserved.
Dropping the guard releases the button immediately. A release can activate
the underlying control even when the press ends early.

Enable the `macos-desktop` feature for main-display snapshots on macOS 14
or later. On a worker thread, `desktop::capture(pid)` returns RGB pixels
in logical points and visible window bounds. The PID groups the metadata.
The image includes other applications and excludes the host and cursor.
Obtain screen access and user consent first. Use `desktop::inspect` to read
the exact control under a point or the focused button without AX actions.
For keyboard input, compare the snapshot's `keyboard_owner` with
`desktop::inspect::focused_pid()` in the callback. When Accessibility
cannot identify the owner, both may be absent. Always verify the screen.

These APIs are host capabilities. They register no model tools. Keep the
window-scoped tool driver for callers that only need access to one window.

### Ask for RoomKit Live in French

Use a Mac with Google Chrome in `/Applications`, Xcode command line tools,
Accessibility access and permission to read window titles. For speech input
use macOS 26+, the macOS 26 SDK and an installed French speech model.
Allow microphone access only for `--mic`. This example uses the system's
French voice Amélie. Choose another installed voice with `--voice`.

```sh
uv run --no-project --isolated --with '.[roomkit]' python ../roomkit-examples/python/desktop/native/roomkit_voice_browser.py --mic
```

After the prompt, say “Va sur Google, cherche RoomKit Live, clique sur le
résultat, dis-moi quand tu arrives sur le site et explique-moi de quoi ça parle.”

The microphone records a single 10-second command. A temporary helper uses
Apple's local Speech framework. The host removes the recording after the
command and sends the transcript to a RoomKit agent in memory. The example
uses a bounded local policy for this particular task. It needs no model key.

1. The host opens a fresh Chrome profile, binds only its temporary start
   window and clicks a fixed Google search URL for `roomkit live`.
2. The agent selects a named result only when its HTTPS origin is
   `roomkit.live` or `www.roomkit.live`. Nested frames are ignored. A
   consent page or verification challenge can require manual input in
   this window. The default wait is 60 seconds per page. Use `--wait`
   to change it. If verification fails, the agent stops.
3. The host announces arrival after checking the main web area's origin,
   reads it again, then speaks a short French summary based on concepts
   present in the page. If it cannot match the expected content, it quotes
   an excerpt or reports that there was too little text. The host closes
   its browser process and removes the temporary profile on exit.

To exercise both the recognizer and speech output without the microphone,
generate a sample command, or pass your own audio file.

```sh
say -v Amélie -o /tmp/roomkit-command.aiff "Cherche RoomKit Live sur Google et lis le site."
uv run --no-project --isolated --with '.[roomkit]' python ../roomkit-examples/python/desktop/native/roomkit_voice_browser.py --audio /tmp/roomkit-command.aiff
```

For a test independent of Google and speech recognition, request direct
navigation explicitly. The agent still clicks an accessibility link in
Chrome and reads the live website. There is no automatic switch to this mode.

```sh
uv run --no-project --isolated --with '.[roomkit]' python ../roomkit-examples/python/desktop/native/roomkit_voice_browser.py --text "Ouvre RoomKit Live" --direct
```

Use `--save-audio DIR` to save each response as an AIFF file in an existing
directory, `--silent` for text output, or `--no-cursor` to hide the overlay.
Only the fixed search and normal browser traffic leave the machine. The
profile is temporary, but this is a live desktop with real network requests.

## Cua Driver

Observe a desktop using Cua Driver's stdio MCP server. The host selects the
command, arguments and desktop. Each window tool call starts a short-lived
process. A host can also launch the driver inside a Space under its desktop user.

### Linux

Tested with Cua Driver 0.82.0. Install it in the graphical session and use `CuaDriver.detect_local()`
in Python or `CuaDriver::detect_local()` in Rust. On Linux this launches
`cua-driver mcp --direct`. The launcher inherits the session environment and
sets `CUA_DRIVER_RS_DISABLE_A11Y_ADVERTISE=1` on the child. This prevents Cua
from advertising a screen reader on the user's bus, which can start Orca.
RoomKit does not change desktop preferences. Enable toolkit accessibility in
the session if applications do not expose their AT-SPI trees.

- **X11** requires access to the display, the user's session bus and AT-SPI.
  Window activation depends on the window manager. Foreground input may move
  the pointer or change focus.
- **Wayland** depends on the compositor. RoomKit sets
  `CUA_DRIVER_RS_ENABLE_WAYLAND=1` on the child in a Wayland session unless
  the host already set it. An explicit `0` preserves X11-only operation.
  Window and desktop input were tested with Sway. Screen capture and
  foreground control can require portal consent.
- **GNOME Wayland** has additional restrictions. Cua ships WinRects for
  GNOME Shell 45–49. **Keep WinRects disabled on GNOME 50 and newer**.
  [Cua's compatibility notice](https://github.com/trycua/cua/blob/cua-driver-rs-v0.82.0/libs/cua-driver/wayland-helper/README.md#gnome-shell-compatibility)
  describes crashes that can end the session. On GNOME 50.1 without the
  extension, the AT-SPI tree and a named button click worked, while Cua
  could not verify a window screenshot. RoomKit refuses that capture and
  window pixel actions without falling back to the whole desktop.

### Window tools

Enable each desktop tool independently. `computer_list_windows` returns
window IDs, applications and titles. Pass an ID from the same desktop to
`computer_inspect_window` for its accessibility tree. Window IDs are transient.
Set `include_screenshot` to true for a PNG and its exact window-local pixel bounds alongside the tree. A partial tree can omit visible controls. Click their centers in the latest image. For small controls, add `coordinate_grid: true` to display labeled guides. Their numbers are native window pixels that can go directly into `computer_act`. Cua translates them to the desktop. Text-only
clients can leave it false.

`computer_act` applies one mouse, keyboard or frame action to a listed window. For example, send `{"window_id":"12:34","action":{"type":"press_key","key":"2"}}` to a calculator. A text-only model can click a named accessibility row using `{"type":"click_element","row":3,"name":"OK"}`. Add `"observe":"tree"` to read the resulting window or `"observe":"screenshot"` to also see its pixels in this call. Use it when a completed value or final result needs verification. Omitting it gives the usual input receipt. If the follow-up read fails, the receipt reports the input and the read failure separately. Inspect the window before sending further input.

For Chromium keyboard input, send `{"window_id":"12:34","delivery_mode":"foreground","action":{"type":"press_key","key":"l","modifiers":["ctrl"]}}`. Use the same mode on the following `type_text` and Enter actions. Foreground delivery can raise the window. Omitting the mode preserves background input. Buttons and links with accessible actions often work in the background. Text fields can require focus even when they appear in the tree. Frame changes take no delivery mode. Inspect the window to read its reported frame in desktop units.

For `focus_window`, omit `delivery_mode`. Cua requests persistent activation
of the exact window with `bring_to_front`. Verify the outcome before typing.
For `click`, `double_click`, `right_click`, `drag` and `scroll`, RoomKit reads a
fresh window screenshot in the same MCP session and checks the window ID
and pixel bounds before sending input. For example, `{"type":"scroll","x":80,"y":120,"delta_x":0,"delta_y":-3}`
scrolls down three lines. Positive deltas scroll left and up. Cua supports
one axis and 1–50 lines per action. Unsupported gestures or delivery modes
return an error without replaying the action or switching to foreground.

The `computer-use` feature of `roomkit-tools-roomkit` provides the
`ComputerListWindows`, `ComputerInspectWindow` and `ComputerAct` adapters. Each takes its
configured tool. The inspection adapter returns text by default and sends
requested pixels as a separate RoomKit image part. Hosts can implement
`ComputerBackend` for another desktop service.

An observation has a 30-second deadline. The listing contains at most 256
windows. Window records and accessibility text have a 100,000-byte budget
before the truncation notice. An image over 4 MiB is refused. Capture requires
the desktop permissions of Cua Driver.

```rust,no_run
use std::sync::Arc;
use roomkit_tools_computer_use::{
    ComputerBackend, ComputerInspectWindowInput, ComputerInspectWindowTool,
    ComputerListWindowsInput, ComputerListWindowsTool, CuaDriver,
};
use tokio_util::sync::CancellationToken;

# async fn example() -> Result<(), roomkit_tools_core::ToolError> {
let backend: Arc<dyn ComputerBackend> =
    Arc::new(CuaDriver::new("cua-driver".into(), vec!["mcp".into()]));
let cancel = CancellationToken::new();
let windows = ComputerListWindowsTool::new(Arc::clone(&backend))
    .call(ComputerListWindowsInput {}, &cancel).await?;
if let Some(window) = windows.data.windows.first() {
    let observation = ComputerInspectWindowTool::new(backend).call(
        ComputerInspectWindowInput {
            window_id: window.window_id.clone(),
            include_screenshot: false,
            coordinate_grid: false,
        },
        &cancel,
    ).await?;
    println!("{}", observation.text);
}
# Ok(())
# }
```

## Try it on a desktop

`CuaDriver::detect_local()` (Python: `CuaDriver.detect_local()`) finds an installed
local driver. Any `ComputerBackend` can report its availability with
`is_available()`. Discovery inspects the launcher without starting a process or
reading the desktop. A configured remote launcher still needs a live connection
test to establish that the remote desktop is ready. For a Linux Cua desktop Space
with its guest driver installed, use `CuaDriver::for_space("local:ubuntu")`
(Python: `CuaDriver.for_space("local:ubuntu")`).

Open a window on the test desktop and set `CUA_TEST_WINDOW_TITLE` to part of
its title. With `cua-driver` on `PATH`, run this from the repository root. The
test lists the windows, finds the matching one, then inspects it first as text
and again with a PNG.

```sh
CUA_TEST_WINDOW_TITLE='Notes' cargo test -p roomkit-tools-computer-use --test desktop -- --ignored
```

Set `CUA_TEST_EXPECT_TEXT` to check for a known string in the accessibility
tree. To test a Space, use `CUA_TEST_PROGRAM` for the launcher and
`CUA_TEST_ARGS` for the JSON array of arguments that launches the driver's
stdio MCP server inside that Space.

### Host-only primary display

A trusted host can request the complete primary screen. This can reveal
sensitive content from other applications. The window tools never expose
these methods. Keep approval and target selection in the host.

```python
from roomkit_tools import CuaDriver

async def point_at_selection(choose_and_approve):
    driver = CuaDriver.detect_local()
    if driver is None:
        raise RuntimeError("Install Cua Driver first")
    try:
        frame = await driver.capture_desktop()
        point = await choose_and_approve(frame)
        if point is None:
            return None
        x, y = point
        return await driver.act_desktop(
            frame["sequence"], {"type": "move_cursor", "x": x, "y": y}
        )
    finally:
        await driver.close_desktop()
```

Rust uses the same method names, with a final `&CancellationToken` on
`capture_desktop` and `act_desktop`. The frame contains a single-use `sequence`,
`display` (`primary`), a PNG `screenshot` (`mime_type`, `base64`),
`screenshot_width`, `screenshot_height`, `screen_width`, `screen_height`,
`scale_factor` and `windows`. Where Cua includes window geometry, each window
has a `window_id` and `bounds` in desktop units. Otherwise `windows` is null.
The list does not establish keyboard focus.

Use top-left **screenshot pixels** for `move_cursor`, `click`, `double_click`,
`right_click`, `drag` and `scroll`. These control the actual desktop pointer.
`move_cursor` needs Cua Driver 0.87.0 or later, which moves it with `hover`.
The application at the point receives the action, even when it is not in front.
A click can bring it forward.
Use window tools for text and keys. Timed button holds are unsupported.
The result contains `effect` and `message`. A receipt does not prove an
application processed the input.

Captures reuse one process across driver clones. A new capture, a window
action or closing the session invalidates the previous sequence. Before
dispatch, RoomKit consumes the sequence and compares a new capture with the
approved PNG, geometry and available window identities. Even an animation
can invalidate the frame. Obtain fresh approval after a change. The check
and dispatch are separate operations, so a race remains possible.
Closing the session or dropping the last driver releases the process.
