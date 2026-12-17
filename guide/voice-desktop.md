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

Wait for `Listening · Mac desktop · vision on`. If the terminal says
`browser only`, restart with `--desktop`. The `--vision` flag adds images
to the observations available in the selected mode.

## Open an app and verify the result

The model is instructed to use tools silently and answer in one short
sentence after checking the result. Ask for a description when you want
more detail. The model chooses the words and the tools.

For example, with a visible app running under Python, try these requests.

1. “Ouvre RoomKit Assistant.”
2. “Regarde la fenêtre devant moi.”
3. “Va dans les profils d’agents.”

`app_open` looks for a matching visible app or an exact window title
under a runtime such as Python. This handles development builds without
an installed app bundle. The host brings the selected window forward,
checks that it is in front and returns its current controls and, with
vision, a fresh image. A request for another observation uses
`computer_current_window`. Keep sensitive windows out of the foreground.
The Dock and the rest of the screen are outside a single window image.

Look for `front` and `image + text` in the terminal. The host reports
`sent` for dispatched input. A change in the accessibility tree can help
identify a new view, but the model must still check the requested result.
If the tree changed before dispatch, `refreshed` means the host returned
a new observation without sending the old gesture.

## Describe a browser you already have open

Leave a harmless page visible in the browser. Try two separate turns.

1. “Ouvre mon navigateur web existant.”
2. Change tabs yourself and ask “Et maintenant, dis-moi ce que tu vois.”

Look for `browser_existing` followed by `browser_read` in the terminal.
The first call looks for a visible browser window on the current desktop.
It prefers a browser already in front, or a single matching window.
If several windows are plausible, name the browser or choose a window by
title. A minimized or hidden window may need to be restored first.

The host asks macOS to activate a background browser without sending a URL.
It reads the selected window by its handle. The second call reads that
same window again, including the current tab's accessible title, page
origin and text when available. With `--vision`, each inspection also
requests a fresh image of this window. If capture fails, the host tries
a text-only observation. Pixel clicks and drags require a current image.

A request to open a new public website can still use `browser_open` in
temporary Chrome. Say “Reviens à mon navigateur existant” to select
a personal window again. The assistant uses the desktop tools for controls
in that window.

Some browsers acknowledge an accessibility click even when the page stays
put. For an ordinary link, the assistant should check the page again. If
the link is still visible with vision enabled, it can propose a click at
the link's position. That requires a fresh spoken confirmation. A later
read verifies where the browser landed.

## Try another app

Try a new, unsaved document in a low-risk app before using personal content.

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

The agent pointer starts in the center of the active display and stays
there until the first action with a target position. Its nonactivating
macOS panel ignores clicks and leaves your own pointer in place.
Its label follows connection, listening, speech
detection, thinking, tool activity, confirmation, refusal and actual audio
playback. The agent's pointer moves to targets reported by the native
driver, follows posted drag events and parks near the top right after
the action. Actions without target coordinates only change the label.
The pointer can lag input and does not certify success. Use `--no-cursor`
to hide it or `--no-transcript` to hide both sides of the transcript
in the terminal.

## How an action reaches the Mac

- `app_list` searches installed names. A query also returns matching visible
  windows. If no existing window matches, `app_open` can launch an exact
  installed name. The host waits briefly for a window. When no window
  appears the launch stays unverified.
- `computer_list_windows` searches by application or title.
  `computer_focus_window` raises a listed window without moving or clicking
  it. `computer_inspect_window` reads one listed window without activating it.
  To switch targets, the agent requests a fresh listing.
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
  sensitive labels. Moving or resizing a window, or opening an app whose
  name is missing from the transcript, also requires confirmation. The
  answer applies to the same arguments and, for gestures, window version
  on the next turn within 30 seconds. This is a heuristic.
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
