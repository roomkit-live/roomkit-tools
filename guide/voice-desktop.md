# Control a Mac by voice

Use one RoomKit realtime conversation to launch apps, select existing
windows, click controls, type, send keyboard shortcuts, scroll, drag and
resize windows. The same model can [browse public sites](realtime-browser.md).
A separate on-screen pointer shows what the agent is doing.

<img src="assets/voice-cursor.png" alt="RoomKit pointer in the listening state" width="218">

## Start a session

Use a Mac with Python 3.12+, uv, Rust and the Xcode command line tools.
Allow the terminal to use the microphone and Accessibility. Screen
Recording permission is needed for some titles, scrolling and screenshots.
Window captures require macOS 14 or later. The isolated browser tools
also need Google Chrome in `/Applications`.

**`--desktop` enables real input in personal applications.** It includes
live browsing. The voice provider receives microphone audio and tool
results, which can contain installed app names, window titles and accessible
text. With `--vision` the model can also see unredacted images of the
selected window. Close sensitive content before starting. For browser-only
control, use [`--live` without `--desktop`](realtime-browser.md).

Set `OPENAI_API_KEY` in the environment and run from the repository root.

```sh
uv run --no-project --isolated --with '.[roomkit]' \
  --with 'roomkit[local-audio,webrtc-aec,realtime-openai]>=0.124' --with pillow \
  python examples/roomkit_realtime_browser.py --desktop --vision --full-duplex
```

Wait for `Listening · Mac desktop`. Try a new, unsaved document in a
low-risk app before using personal content.

1. “Ouvre TextEdit et crée un nouveau document vide.”
2. “Écris « Bonjour depuis RoomKit » dans ce document et relis le texte.”
3. “Déplace cette fenêtre vers la gauche et donne-lui une largeur de 650 points.”
4. “Ouvre la calculatrice. Reviens ensuite à mon document TextEdit.”
5. “Stop.”

Ctrl+C in the terminal stops the session independently of speech. Personal
applications and documents stay open. The assistant cannot undo an input
that has already reached an app.

For Gemini, use `GEMINI_API_KEY`, replace `realtime-openai` with
`realtime-gemini` and add `--provider gemini`. For text-only observation,
omit `--vision` and `--with pillow`. This keeps accessible controls,
typing, keyboard shortcuts, scrolling and window placement available.
Scrolling uses a local capture to determine pixel scale.

## Follow the pointer

One nonactivating macOS panel stays visible for the whole session. It
ignores mouse clicks. Its label follows connection, listening, speech
detection, thinking, tool activity, confirmation, refusal and actual audio
playback. The agent's pointer moves to targets reported by the native
driver, follows posted drag events and parks near the top right after
the action. Actions without target coordinates only change the label.
The pointer can lag input and does not certify success. Use `--no-cursor`
to hide it or `--no-transcript` to hide spoken requests in the terminal.

## How an action reaches the Mac

- `app_list` searches installed names. `app_open` resolves one installed
  name and asks macOS to launch or activate it. An app may present a dialog
  or have no visible window. The agent can list windows again.
- `computer_list_windows` reports visible windows, optionally filtered by
  application. `computer_inspect_window` binds the native driver to one
  listed handle. To switch targets, the agent requests a fresh listing.
  The old driver stops when the new target is selected.
- The agent gets a version, a page of numbered accessibility rows and, with
  vision, an image with the original pixel dimensions. A new inspection
  replaces that version. An accessible click uses the label resolved by the
  host. Pixel clicks and drags require vision.
- The host serializes actions. It checks the window again before dispatch
  and returns a fresh observation afterwards when possible. A changed tree,
  a replaced window or new speech can invalidate an outstanding proposal.
  Desktop keyboard and pointer input requests foreground focus.
- The host asks for a fresh spoken “oui” for a pixel click, drag, Return,
  deletion key, selected shortcuts, certain text entries and controls with
  sensitive labels. The answer only applies to the same arguments and
  window version on the next turn, within 30 seconds. This is a heuristic.
  A shortcut or control can still affect data, other apps and services.
  macOS permissions and the native driver's protected-field checks apply.
- Optional `--jev` sends the transcript and proposed action, potentially
  including typed text, to TypeSafe. Add `typesafe` to the RoomKit extras
  and set `TYPESAFE_API_KEY` for this option. A high risk score or unavailable
  check blocks the proposal. See [audio and tool diagnostics](realtime-browser.md#what-the-terminal-shows).

The [desktop tools](../examples/live_desktop.py) use the same Rust
[window driver](../crates/roomkit-tools-computer-use/README.md) as the
[local form exercise](../examples/roomkit_native_actions.py). Apps differ
in their accessibility support. The driver cannot guarantee delivery to
every control, a hidden window or a system permission dialog.
