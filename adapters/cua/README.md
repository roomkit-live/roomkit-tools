# RoomKit Tools Cua adapter

Use this Rust adapter when a host supervises the foreground desktop, including the
Dock, menu bar and system search. The adapter links
[Cua Driver 0.82.0](https://github.com/trycua/cua/releases/tag/cua-driver-rs-v0.82.0)
directly on macOS. It starts no server and requires no Python runtime.
The separate workspace keeps the Cua Git checkout out of the base tools.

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
   A click sequence expands into individual clicks, each requiring supervision.
3. Keep one input writer. Verify the target, obtain consent and recheck the
   screen. Pass the expected external foreground PID and a target check to
   `roomkit_tools_cua::begin`. The callback can run several times, including
   after cursor movement and between text chunks.
4. Poll a returned `PointerHold` every frame. Drop it to release early. A
   mouse-up can activate a control. Check the next frame before acting again.
   A delivery error can follow partial input. Never retry automatically.

The adapter uses Cua's desktop input and display sessions. Foreground events
reach the visible control, which can belong to another process. The host must
track keyboard ownership and panel identity. Cua refuses input to recognized
security prompts. The host owns any further restrictions and confirmation UI.
There is no fallback to a second driver.

## Typed gestures

Hosts with a separate action protocol can construct `Gesture::TripleClick`,
`Gesture::ScrollPixels`, `Gesture::Drag` and `Gesture::Browser` directly.
The standard catalogue stays unchanged. Use `Gesture::shortcut` to normalize
keyboard aliases before review. The embedded driver supports F1 through F12.

Check both endpoints of a drag. Record the pointer before planning and skip
cursor travel for this gesture. The driver requires the pointer to remain at
the start before pressing. It sends one release on completion or interruption.
Pixel scroll deltas are positive to the right and down. A browser search
takes a fixed HTTPS endpoint from the host. Validated web addresses go
to the macOS URL handler. Browser back uses Cua in a focused browser.

## Checks

Run on macOS with Apple's command line tools. These tests never post input.

```sh
cargo fmt --manifest-path adapters/cua/Cargo.toml -- --check
cargo clippy --locked --manifest-path adapters/cua/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path adapters/cua/Cargo.toml
cargo test --locked -p roomkit-tools-computer-use --features macos-desktop
```
