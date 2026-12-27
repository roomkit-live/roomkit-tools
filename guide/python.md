# Python and RoomKit integration

See [installation](installation.md) for source and wheel setup. The distribution
name is `roomkit-tools`; the import name is `roomkit_tools`.

## Two ways to call the tools

| Use | Example | Result |
| --- | --- | --- |
| Standalone async API | `await read.read("notes.txt")` on a `ReadTool` | Rust `data`/`text` envelope as a Python dictionary |
| RoomKit tool selection | `tools=[Read(await ReadTool.create("./project"))]` | The same Rust-derived input schema; the model reads `text`, the host gets `data` as the call's structured content |

Most tools have a short RoomKit class (`Read`, `Grep`, `ViewImage`) and a
standalone tool (`ReadTool`, `GrepTool`, `ViewImageTool`). The RoomKit class
takes the built tool, as the Rust adapter does: `Read(tool)`.
Process tools share a `ProcessSession`; output tools share an `OutputStore`.
[Agent delegation](agents.md) and [telephony](telephony.md) use backends
supplied by the host.

## Minimal standalone call

```python
import asyncio
import tempfile
from pathlib import Path
from roomkit_tools import ReadTool

async def main():
    with tempfile.TemporaryDirectory() as root:
        Path(root, "notes.txt").write_text("Status: ready\n", encoding="utf-8")
        read = await ReadTool.create(root)
        result = await read.read("notes.txt", offset=1, limit=5)
        print(result["data"]["lines"])
        print(result["text"])
        print(read.definition()["input_schema"])

asyncio.run(main())
```

`call(arguments)` accepts a JSON-shaped dictionary validated against the actual
Rust input type. Host configuration, such as root directories and byte budgets,
is supplied at construction, not by the model. The tool definition also exposes
an output schema. Results report their own truncation or pagination; inspect
those fields before treating a preview as complete.

## Selecting tools in RoomKit

```python
from roomkit import AIChannel
from roomkit_tools import Edit, EditTool, Read, ReadTool, Workspace, Write, WriteTool

workspace = Workspace("./project")
agent = AIChannel(
    "assistant",
    provider=provider,  # A RoomKit provider configured by your application.
    tools=[
        Read(await ReadTool.create(workspace)),
        Write(await WriteTool.create(workspace)),
        Edit(await EditTool.create(workspace)),
    ],
)
```

This is a fragment for an existing host. For room creation, channel attachment,
input delivery and cleanup, run the complete [read example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/files/roomkit_read.py).

`create` resolves the root and validates bounds asynchronously in Rust; the
directory must exist by then. A `Workspace` captures an absolute root and
resolves it at first use, so a failed `create` can be retried with it. Each
tool is selected explicitly. RoomKit retains argument validation, policies, hooks and turn
cancellation. No RoomKit Rust checkout or extra tool server is required.

Sharing `Workspace` coordinates `Write`, `Edit`, `Patch`, `Move`, `Copy`,
`MakeDirectory` and `Trash` with one native mutation lock. Read-only tools use its path without that lock. Passing equal
path strings to separate writers does not create a shared lock. External
editors and shell commands are not coordinated by the workspace.

## Results and errors

Errors inherit from `ToolError`: `InvalidInputError`, `AccessRefusedError`,
`LimitExceededError`, `UnsupportedResourceError`, `ToolIOError` and
`ForkedProcessError` (see [processes that fork](#processes-that-fork)). I/O messages
omit OS diagnostics and host paths. For local diagnostics, `ToolIOError.errno`
holds the numeric OS error code when available and `None` otherwise.
Cancellation remains `asyncio.CancelledError`.
Async construction keeps root resolution off the Python event loop. Each native
tool call has its own cancellation scope; native wrappers can be reused across
event loops. A result that arrives after its event loop was closed is discarded
without an error report. The optional `RoomKitAgentBackend` is tied to one asyncio loop.
JSON argument encoding can also raise Python `TypeError` or `ValueError` before
Rust validation.

At normal interpreter exit, an automatic hook cancels outstanding native calls,
refuses new calls and drains Python-facing tasks and completion callbacks before
Python finalizes. The hook releases the GIL while waiting; abandoned or cancelled
awaiters cannot leave callbacks attaching to a finalized interpreter. This does
not replace explicit `ProcessSession` and `OutputStore` cleanup or handle abrupt termination.
Already-issued blocking I/O can delay exit until it returns.

### Processes that fork

The first awaited native call, such as a tool's `create` or a RoomKit handler,
starts the threads that run every tool, and `fork()` does not copy threads. In a
child forked after that call, every native tool call, including tool creation,
raises `ForkedProcessError` at once, and the exit hook returns without waiting
for the parent's calls. Importing `roomkit_tools` and constructing tool classes
start no thread. Create and call tools only in processes forked before the
first awaited call, or start workers with the `spawn` or `forkserver` method of
`multiprocessing`. A fork that happens while native calls are running can, in
rare cases, leave the child blocked on a lock held by a native thread at the
time of the fork, before any of these checks run; a child that ends with
`os._exit`, as `multiprocessing`'s fork workers do, avoids the exit path, but
`spawn` is the safe choice:

```python
import multiprocessing

context = multiprocessing.get_context("spawn")
```

The RoomKit classes expose the Rust-derived input schema through its `Tool` protocol.
A handler returns the tool's `text`, which the model reads again on every later
request, and leaves its `data` as the call's structured content,
`{"data": ...}`: an `ON_TOOL_CALL` hook reads it as `event.structured_content`,
and the model never does. Called outside a RoomKit tool call, it returns the text
alone, except that the plan, agent, process and output adapters, and a `Shell`
with an output store, still refuse such a call. `ViewImage` returns typed text and
image parts instead of embedding pixels in ordinary text. Refusal and resource failure stay
distinct: every RoomKit adapter raises `ToolRefusedError` for `InvalidInputError` and
`AccessRefusedError`, `ToolFailedError` for `LimitExceededError` and
`UnsupportedResourceError`, and lets `ToolIOError` and other errors propagate for
RoomKit to report without their message. Importing `roomkit_tools` and
building these tools and adapters does not import or require RoomKit; calling
their RoomKit handlers does.

## Owning resources

| Resource | Host responsibility |
| --- | --- |
| Rooted file/code/image tool | Choose a workspace and limits; no explicit close is required |
| `ProcessSession` | Keep alive for the conversation; close to stop jobs and release records, or `close_owner(owner)` for one owner's jobs |
| `OutputStore` | Close after command/session shutdown; logs are temporary |
| `RoomKitAgentBackend` | Close before `RoomKit`; it owns child instances/providers and task cleanup |

The RoomKit shell, process and output tools keep each room and agent's jobs and
archives under `roomkit_owner(room_id, channel_id)`. The host passes that key as
`owner=` to `ProcessSession` and `OutputStore` methods to list, read, stop or
release them; see [process ownership](processes.md#persistent-processes).

Prefer `async with` for resources that support it. A process or output-store
`close()` result of `False` means cleanup is still pending, not successful
shutdown. Their context managers raise on incomplete cleanup. See
[process lifecycle](processes.md) and [agent lifecycle](agents.md) for cancellation
and retry semantics. A cancelled mutation or start can already have effects;
observe state before retrying.

## Supervised foreground access on macOS

The 19 host APIs in `roomkit_tools.foreground` use the same Rust driver as the
[macOS foreground adapter](../crates/roomkit-tools-computer-use/README.md#integrate-a-supervised-foreground-desktop).
Importing the module performs no capture, input or model tool registration.
Calls that require the native desktop raise `UnsupportedResourceError` on
other systems.

Get permission before capturing or controlling the display. Run `capture(pid)`
on a worker thread on macOS 14 or newer. The PID groups the visible windows
in a `Snapshot`. Its pixels include other applications. Unpack
`rgb, width, height = snapshot.pixels` for packed RGB bytes with one pixel
per logical point. `windows`, `background` and `panels` hold `DesktopWindow`
bounds. `right` and `bottom` are exclusive.

`focused_pid`, `focused_labels`, `focused_secure`, `focused_text`,
`button_labels`, `control_labels`, `sheet_button`, `close_owner`, `panel_hit`,
`menu_bar_item`, `quit_menu_item`, `application_exited` and `has_modal_dialog`
inspect the desktop without sending input. Use them to recheck the specific target the
user approved. A PID alone cannot identify a control or a panel.
The three functions that read labels return an empty list for a control without
a label and `None` if the application did not answer. Treat `None` as an unknown
control, not as a harmless one.
Before typing, `focused_secure` tells whether the field hides its text, as a
password field does. Before the key that erases a character, `focused_text` tells
whether it edits a text or can delete what is selected.

```python
from roomkit_tools.foreground import ForegroundInput

def approved_click(pid, point, still_target):
    # The host has already obtained approval and reserved its single writer.
    ForegroundInput.check_ready(pid, None)
    ForegroundInput.Click(point).send(pid, still_target)
```

Use the PID observed by `ForegroundInput.foreground_pid()`. The synchronous
`still_target` callback must return a boolean. Rust can call it again between
clicks or text chunks. On an error, observe the result before deciding what
to do next. Never automatically retry an input.

The eight constructors are `Move(point)`, `Click(point)`, `RightClick(point)`,
`DoubleClick(point)`, `LongPress(point)`, `Scroll(point, lines)`, `Press(key, modifiers)`
and `Text(text)`. Positive scroll counts move down. For interpolation, keep
one `route = PointerTravel()` per movement. Call `PointerTravel.advance(route, point)`
on each frame until it returns true and recheck the destination before delivery.

For a long press, `begin(pid, still_target)` returns a `PointerHold`. Other
gestures finish immediately and return `None`. Keep the hold on its writer
thread, use it as a context manager and call `poll()` each frame until true.
Leaving the block releases the button even on cancellation. An external driver
can supervise its own release callback with `PointerHold.from_release`.

## Schemas and customization

Rust types define model inputs, output schemas and validation. Python does not
maintain independent filesystem or process implementations. Customize the host
configuration or select fewer tools to restrict an agent's capabilities.

Search uses an open Rust `SearchBackend` interface with built-in Python factories.
Agent execution accepts Rust or Python backends. Adding a new Rust search backend
to Python requires a binding factory; a custom Python agent backend implements
the async protocol directly. Neither interface configures the main AI provider.

[Documentation index](README.md) · [Project overview](../README.md)
