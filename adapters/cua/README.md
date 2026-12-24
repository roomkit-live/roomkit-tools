# RoomKit Tools Cua adapter

Use this Rust adapter when a host supervises the foreground desktop, including the
Dock, menu bar and system search. The adapter links
[Cua Driver 0.84.1](https://github.com/trycua/cua/releases/tag/cua-driver-rs-v0.84.1)
directly on macOS. It starts no server and requires no Python runtime.
The separate workspace keeps the Cua Git checkout out of the base tools.

A host that also runs on Linux or Windows should use the
[foreground adapter](../foreground/README.md). It wraps this one on macOS and
adds capture, inspection and focus behind one interface.

For a remote Space or a window identified through MCP, use
[`CuaDriver`](../../crates/roomkit-tools-computer-use/README.md#cua-driver).

## Linking the host

Use the same macOS deployment target for Cargo and the app bundle.
For a macOS 14 host, set `MACOSX_DEPLOYMENT_TARGET = "14.0"` under `[env]`
in the host workspace's `.cargo/config.toml`. When targeting earlier systems
that use an `@rpath` reference to Swift concurrency, include `/usr/lib/swift`
in the executable's runtime search paths. Cargo link arguments apply only
to the package that declares them.

## Host responsibilities

1. Offer selected `gestures::catalog()` definitions. Decode a complete call with
   the matching tool's `decode` method after handling any host approval fields.
2. Validate **all** returned gestures against the observed main display size
   before acting. Coordinates are logical points measured from the top left.
   A click sequence expands into individual clicks, and a drawing into
   individual strokes, each requiring supervision. The driver cannot tell a
   canvas from a list of files: a stroke drags what is under it if no pen is
   active.
   `gestures::fill_secret` adds a tool that names a saved [secret](../../guide/secrets.md).
   `begin` refuses its gesture: the host reads the value and types it itself.
3. Keep one input writer. Verify the target, obtain consent and recheck the
   screen. Pass the expected external foreground PID and a target check to
   `roomkit_tools_cua::begin`. The callback can run several times, including
   after cursor movement and between text chunks.
4. Poll a returned `PointerHold` every frame. Drop it to release early. A
   mouse-up can activate a control. Check the next frame before acting again.
   `begin` types a whole text before it returns. To let the user stop in the
   middle, open a `TextInput` and commit one chunk at a time. In the same way,
   `begin` draws a whole stroke, and `Drawing` draws one short part at a time.
   It stops on Escape, a modifier, another button or a pointer moved by hand.
   A delivery error can follow partial input. Never retry automatically.

The adapter uses Cua's desktop input and display sessions. Foreground events
reach the visible control, which can belong to another process. The host must
track keyboard ownership and panel identity. Cua refuses input to recognized
security prompts. The host owns any further restrictions and confirmation UI.
There is no fallback to a second driver.

## Checks

Run on macOS with Apple's command line tools. These tests never post input.

```sh
cargo fmt --manifest-path adapters/cua/Cargo.toml -- --check
cargo clippy --locked --manifest-path adapters/cua/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path adapters/cua/Cargo.toml
cargo test --locked -p roomkit-tools-computer-use --features macos-desktop
```
