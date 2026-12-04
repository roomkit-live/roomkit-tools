# roomkit-tools-computer-use

Observe a desktop using Cua Driver's stdio MCP server. The host selects the
command, arguments and desktop. Each call starts a process with that command
and the host's environment. A local installation uses `cua-driver mcp`.
A host can instead launch the driver inside a Space under its desktop user.

Enable each desktop tool independently. `computer_list_windows` returns
window IDs, applications and titles. Pass an ID from the same desktop to
`computer_inspect_window` for its accessibility tree. Window IDs are transient.
Set `include_screenshot` to true for a PNG and its exact window-local pixel bounds alongside the tree. A partial tree can omit visible controls. Click their centers in the latest image. For small controls, add `coordinate_grid: true` to display labeled guides. Their numbers are native window pixels that can go directly into `computer_act`. Cua translates them to the desktop. Text-only
clients can leave it false.

`computer_act` applies one mouse, keyboard or frame action to a listed window. For example, send `{"window_id":"12:34","action":{"type":"press_key","key":"2"}}` to a calculator. A text-only model can click a named accessibility row using `{"type":"click_element","row":3,"name":"OK"}`. Add `"observe":"tree"` to read the resulting window or `"observe":"screenshot"` to also see its pixels in this call. Use it when a completed value or final result needs verification. Omitting it gives the usual input receipt. If the follow-up read fails, the receipt reports the input and the read failure separately. Inspect the window before sending further input.

For Chromium keyboard input, send `{"window_id":"12:34","delivery_mode":"foreground","action":{"type":"press_key","key":"l","modifiers":["ctrl"]}}`. Use the same mode on the following `type_text` and Enter actions. Foreground delivery can raise the window. Omitting the mode preserves background input. Buttons and links with accessible actions often work in the background. Text fields can require focus even when they appear in the tree. Frame changes take no delivery mode. Inspect the window to read its reported frame in desktop units.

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
