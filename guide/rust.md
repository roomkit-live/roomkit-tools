# Rust integration

Tools are ordinary Rust libraries. Select individual crates without depending on
Python, RoomKit or a model provider. Each implementation derives schemas from its
actual input and output types and returns typed errors and structured output.

## Add a crate

The library crates are published to crates.io:

```toml
[dependencies]
roomkit-tools-fs = "0.2"
tokio = { version = "1", features = ["macros", "rt"] }
tokio-util = { version = "0.7", features = ["rt"] }
```

For unreleased changes, depend on a checkout next to your application,
`roomkit-tools-fs = { path = "../roomkit-tools/crates/roomkit-tools-fs" }`, or
on a Git revision, which selects a crate by package name; pin the exact
revision you intend to consume:

```toml
[dependencies]
roomkit-tools-fs = { git = "https://github.com/roomkit-live/roomkit-tools", rev = "<commit>" }
```

The minimum supported Rust version is 1.94.

For a file beneath the current directory:

```rust
use roomkit_tools_fs::{ReadInput, ReadTool};
use tokio_util::sync::CancellationToken;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let read = ReadTool::new(".").await?;
    let result = read
        .read(ReadInput::new("README.md"), &CancellationToken::new())
        .await?;
    print!("{}", result.text);
    Ok(())
}
```

The limits and configuration structs stand for Python's constructor keywords:
set the fields you need and take the rest from their defaults, as in
`ReadLimits { max_lines: 200, ..ReadLimits::default() }`.

Within this repository, `cargo run --manifest-path ../roomkit-examples/rust/tools/Cargo.toml --locked --example read_file` runs a complete
self-contained check. More examples are listed in the [example index](../examples/README.md).
Run `cargo doc --workspace --no-deps --open` for field-level API documentation.

## Crate boundaries

| Crate | Responsibility |
| --- | --- |
| `roomkit-tools-core` | Definitions, schemas, structured output and errors; no I/O or async runtime |
| `roomkit-tools-fs` | Text files, discovery, revisions, mutations, comparisons, structured patches, moves, copies, directories and the trash |
| `roomkit-tools-process` | Shell, persistent jobs, output stores, owner scopes and cleanup |
| `roomkit-tools-code` | Tree-sitter outlines for Rust, Python and TypeScript |
| `roomkit-tools-image` | Local image decoding and bounded PNG previews |
| `roomkit-tools-http` | Internal: the DNS-pinned transport, origin policy and body limits the web and search crates share |
| [`roomkit-tools-checklist`](checklist.md) | One local checklist per host-selected scope |
| [`roomkit-tools-accounts`](accounts.md) | Read-only Apple Mail and delegated Microsoft Graph operations |
| [`roomkit-tools-agenda`](agenda.md) | A daily agenda and open reminders with host-selected backends |
| [`roomkit-tools-secrets`](secrets.md) | Name passwords by reference and read them from the system keychain or 1Password (`keychain`, `one-password`) |
| [`roomkit-tools-home`](home.md) | Read states and authorize light or switch commands through Hubitat MCP or injected providers |
| [`roomkit-tools-recipe`](recipe.md) | Guide a recipe and retain the current step |
| [`roomkit-tools-clock`](clock.md) | Compare clocks, inspect calendar dates and convert wall time |
| [`roomkit-tools-maps`](maps.md) | Driving, walking and cycling estimates |
| [`roomkit-tools-weather`](weather.md) | Host-selected weather backend and cached local forecasts |
| [`roomkit-tools-automations`](automations.md) | Scheduled skill tasks with host approval and injectable storage |
| [`roomkit-tools-watches`](watches.md) | Numeric watches with host approval, scheduling and storage |
| `roomkit-tools-web` | Fetching HTTP text and HTML conversion |
| `roomkit-tools-search` | Search contracts and optional service backends |
| `roomkit-tools-memory` | Bounded project notes with pluggable storage and a Markdown backend |
| `roomkit-tools-docs` | Documentation contracts, injected backend and optional `files` snapshot |
| `roomkit-tools-plans` | Plan CRUD contracts, injected storage and bounded memory backend |
| `roomkit-tools-agents` | Agent contracts and facades over an injected `AgentBackend` |
| [`roomkit-tools-telephony`](telephony.md) | Phone tools over an injected `TelephonyBackend` |

Search features `exa`, `ollama` and `openai` are off by default. Enable only the
backends needed by the host. Agent facades own no scheduler: their backend owns
execution, state and resource lifetimes. There is no global tool registry.

## Optional foreground desktop adapter

`adapters/foreground` is a separate workspace for a host that supervises the
visible desktop. `ForegroundBackend` has an implementation for macOS, Linux and
Windows. Depend on it through Git at a fixed revision. See
[its README](../adapters/foreground/README.md) for the permissions and the
responsibilities of the host.

## Optional RoomKit Rust adapter

`adapters/roomkit` is a separate workspace. It pins `roomkit` and `roomkit-ai`
from the `roomkit-rs` repository at an immutable revision; the source is not
required by standalone tools or the Python package. The `roomkit-rs` repository
is not public yet, so building the adapter requires access to it. Consume the
same source and revision to share RoomKit types.

The adapter is not published to crates.io, which refuses its Git dependencies.
Depend on it through Git, and take the tool crates it wraps from the same
revision: a crate from crates.io and the same crate from Git are distinct
crates, whose types do not match.

```toml
[dependencies]
roomkit-tools-roomkit = { git = "https://github.com/roomkit-live/roomkit-tools", rev = "<commit>" }
roomkit-tools-fs = { git = "https://github.com/roomkit-live/roomkit-tools", rev = "<commit>" }
```

Each adapter implements RoomKit's `Tool` trait, the Rust form of Python's Tool
protocol, for filesystem, outline, image, command, process, output, web-fetch and
search tools. Declare them individually in an AI channel's
`AiChannelOptions::tools` as `ToolEntry::Tool(Arc::new(adapter))`, and supply
roots, limits and lifetimes. An adapter serves only its own tool's name and
leaves any other call to the channel's next tool. RoomKit manages argument
validation, policies, hooks and turn cancellation; dropping a call cancels it.
As in Python, a handler answers the tool's `text` as `ToolResult::Text`, which
the model reads, and leaves its `data` as the call's structured content,
`{"data": ...}`, which an `OnToolCall` hook reads as
`ToolCallEvent::structured_content`; `ViewImage` answers text and image parts.
The handler finds its call through RoomKit's task-local `current_tool_call()`:
a host that runs a handler future in a task of its own spawns it with
`roomkit::keep_context`, or the data is lost without an error.
Process/archive owners are derived from the conversation and agent of the
current RoomKit tool call, and a call made outside one is refused:
`roomkit_owner(room_id, channel_id)` returns that key, so the host can pass it
to `ProcessSession` and `OutputStore` methods to reach the jobs and archives of
an agent's calls in a room. Their `owner` is an `Option<&str>`: `None` is the
standalone owner, as Python's `owner=None`, apart from every named owner,
`"default"` included; `close_owner(None)` closes its jobs.

| Capability | Native Rust tool | RoomKit Rust adapter |
| --- | --- | --- |
| Files, outlines, shell/processes, output, web/search | Implemented | Implemented |
| Desktop windows | `NativeDriver` for macOS with optional input to one window, or `CuaDriver` over MCP stdio | `ComputerListWindows`, `ComputerInspectWindow`, `ComputerAct` with the `computer-use` feature |
| Desktop assistance | `LocalDesktop`, or a `DesktopBackend` | `ScreenCapture`, `CameraList`, `CameraCapture`, `ClipboardRead`, `ClipboardWrite`, `ClipboardPaste`, `ActiveWindow`, `SelectedText`, `AudioVolume`, `MediaControl`, `TimerStart`, `TimerList`, `TimerCancel`, `AppList`, `AppOpen` with the `desktop` feature |
| Local network | `LocalNetwork`, or a `NetworkBackend` | `NetworkDevices`, `NetworkCheck` with the `network` feature |
| `view_image` | Implemented | Implemented with optional `image` feature |
| `pdf_read` | Implemented | Implemented with optional `pdf` feature |
| Documentation | Implemented, file backend with `files` feature | Implemented with optional `docs` feature |
| Plan CRUD | Implemented | Implemented with optional `plans` feature |
| Outbound calls, DTMF and blind transfer | Contracts and injected backend interface | Five independent adapters with the `telephony` feature |
| Agent tools | Contracts and injected backend interface | Native RoomKit execution backend not implemented |
| `ask_user` | Contract and injected backend interface | `ask_user_handler(timeout)`, served by RoomKit's human input |

RoomKit Python has a packaged agent backend. This difference is an integration
boundary, not a separate tool implementation.
See [images](images.md), [plans](plans.md) and [agents](agents.md).

## Lifetimes and cancellation

Pass a `CancellationToken` to operations. A returned cancellation does not undo
an already-committed mutation or immediately terminate blocking work. Keep the
Tokio runtime alive while cleanup completes. Use explicit process/store/backend
shutdown: the adapters close nothing, and the host closes the `ProcessSession`,
`OutputStore` and backends it shares between them. State is not durable across
a host restart.

Filesystem roots are access checks for a host-controlled workspace. Shell
commands execute with host permissions and only the environment the host selects
with `CommandEnv`; the initial directory is not a sandbox.
See the tool-family guides for exact resource and cancellation boundaries.

[Documentation index](README.md) · [Project overview](../README.md)

OCR uses the separate `roomkit-tools-ocr` contract and an optional engine,
`roomkit-tools-ocr-rusto` in process or `roomkit-tools-ocr-llama` over a
`llama-server`. Enable the adapter's `ocr` feature for
`Ocr`. See [OCR](ocr.md) for model configuration and native-worker ownership.
