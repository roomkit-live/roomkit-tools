# RoomKit Tools foreground adapter

Use this Rust adapter when an application lets a model work on the desktop that
the user is looking at, and asks for approval itself. It captures the screen,
names the control under a gesture, sends the gesture and gives the keyboard
back. `ForegroundBackend` is the contract. `LocalForeground` is its
implementation for the current system:

| System | Backend | Input | Capture | Inspection |
| --- | --- | --- | --- | --- |
| macOS 14 or later | `CuaForeground` | [embedded Cua Driver](../cua/README.md) | ScreenCaptureKit | Accessibility |
| Linux | `PortalForeground` | XDG RemoteDesktop portal | PipeWire | AT-SPI |
| Windows | `Win32Foreground` | `SendInput` | GDI | UI Automation |

On another system `NoForeground` returns `Error::Unsupported`, so the host still
builds. For a window or a remote Space driven without the user's supervision, use
[`ComputerBackend`](../../crates/roomkit-tools-computer-use/README.md) instead.

The crate has its own workspace. It depends on the Cua Git checkout on macOS and
on zbus 5 through AT-SPI, which the base tools do not use. It is not published to
crates.io: depend on it through Git, at a fixed revision.

## Setting up

```rust,no_run
use roomkit_tools_foreground::{ForegroundBackend, Host, LocalForeground, Log};

let desktop = LocalForeground::new(Host {
    name: "My assistant",
    reviewed: |label| label.eq_ignore_ascii_case("Send"),
    grant: Some("/home/me/.config/my-assistant/desktop.restore".into()),
    log: |line| if let Log::Failure { step, cause } = line {
        eprintln!("{step}: {cause}");
    },
})?;
println!("{} · {:?}", desktop.driver(), desktop.access());
# Ok::<(), std::io::Error>(())
```

Keep one instance for the life of the application. On Linux it holds the
sharing session, and on Windows the UI Automation thread.

- **macOS:** link the host as described in the [Cua adapter](../cua/README.md#linking-the-host).
  Screen Recording and Accessibility are separate permissions.
- **Linux:** building needs `libpipewire-0.3-dev`, `libspa-0.2-dev`, `libclang-dev`
  and `pkg-config`. Call `attach_window` with the host's X11 or XWayland window
  before any other method, then `request_access`. One system dialog grants the
  screen, the pointer and the keyboard. `Host::grant` names the private file that
  restores this grant at the next start.
- **Windows:** make the process per-monitor DPI aware, as winit does. There is no
  permission to request. The backend controls the primary monitor. After
  `follow_foreground(true)` it controls the monitor of the foreground window, one
  at a time. macOS and Linux return `false` and keep their only display.

## Host responsibilities

1. Show frames only after consent. `FrameReader::capture` returns the whole
   display, whichever application is passed. When `Surfaces::Composited`, the
   host's own windows are in the image and no other window is listed.
2. Decode gestures with the re-exported `gestures::catalog()`. Coordinates are
   pixels of the last frame. After `follow_foreground(true)`, they only make sense
   on the display of that frame: compare `Frame::display` with `display()` before
   each gesture and in `still_target`, and drop the gesture if they differ.
   Obtain consent for every display first.
3. Read `labels_at` or `focused_labels` before a gesture. `answered: false` means
   that the application stayed silent: treat the control as unknown, not as
   harmless. `focused_labels` also sets `secure` for a field that hides what is
   typed, as a password field does. Refuse to type there if the user must fill it
   in. An application can hide a text without saying so. Read `focused_text`
   before the key that erases a character: outside a text, it can delete what is
   selected. Only macOS tells it.
   `application_name` tells the user or a journal which application is in front.
   It proves nothing about a target.
4. Call `begin` once per approved gesture. Its `still_target` callback runs again
   after the pointer has moved. A failed gesture may have been partly delivered.
   Never retry it automatically.
5. Poll the returned `Ongoing` every frame until it is complete. A text is typed
   in short parts and `permit` is asked before each one, with
   `NextKey::Activating` when the key could press a focused button. A stroke of
   a drawing moves a few pixels at each poll, with the button down. Dropping it
   stops the text or the stroke and releases a held button.
6. No backend delivers `Gesture::Fill`. Read the [secret](../../guide/secrets.md)
   after the user approves, then type it with `Filling::begin`. It starts and
   continues only while the keyboard is in a field that hides its text, and
   returns `NotHidden` otherwise. Poll it like any `Ongoing`.

Cua refuses keyboard input to the security prompts it recognizes on macOS. The
Linux and Windows backends have no such list: Windows only refuses a window with
more privileges than the host. The host owns every other restriction.

On macOS and Windows a stroke or a long press stops when the user moves the
pointer, presses another button or a key such as Escape. The Linux portal does
not report local input: there the host must watch for a stop itself.

`Host::log` receives no typed text, label, window title, key, path or address.

## Checks

The unit tests never post input. Each system only compiles its own backend.

```sh
cargo fmt --manifest-path adapters/foreground/Cargo.toml -- --check
cargo clippy --locked --manifest-path adapters/foreground/Cargo.toml --all-targets --all-features -- -D warnings
cargo test --locked --manifest-path adapters/foreground/Cargo.toml --all-features
```

The `fixture` feature adds hooks for a host that tests the Linux backend in a
disposable desktop session. Do not enable it in an application.
