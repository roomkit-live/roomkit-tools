# Control a Mac by voice

Use a RoomKit voice conversation to launch apps, select existing
windows, click controls, type, send keyboard shortcuts, scroll, drag and
resize windows. The same model can [browse public sites](realtime-browser.md).
A separate on-screen pointer shows what the agent is doing. Speak into
the microphone and read its reply in the white bubble beside the pointer.

<img src="assets/voice-caption.gif" alt="A French reply appearing gradually next to the RoomKit pointer" width="300">

## Start a session

Use a Mac with Python 3.12+, uv, Rust and the Xcode command line tools.
Allow the terminal to use the microphone and Accessibility. Screen
Recording permission is needed for some titles, scrolling and screenshots.
Window captures require macOS 14 or later. The isolated browser tools
also need Google Chrome in `/Applications`.

**`--desktop` enables real input in personal applications.** The agent can
receive window titles, installed app names and accessible text. Close sensitive
content first. For browser-only control, use [`--live`](realtime-browser.md).

## Share the main display

The full-screen demo defaults to
[GPT-6.3 Astra](https://developers.openai.com/api/docs/models/gpt-6.3-astra)
and [Cohere Transcribe 2.0 2B](https://huggingface.co/mlx-community/cohere-transcribe-2.0-6bit)
in French. **The microphone stays on the Mac.** OpenAI receives provisional and final
transcripts, conversation context, tool results and unredacted images of your
main display, including notifications and private messages. Use `--final-only`
to send speech text only after the full local transcription. The agent moves
and clicks the real mouse without asking for confirmation.

Use macOS 26 or later on Apple silicon. Set `OPENAI_API_KEY` in the terminal.
The [launcher](../examples/roomkit_astra.sh) uses Python 3.12, the local
checkout, WebRTC AEC3 and an isolated MLX worker. If you already have the
RoomKit Assistant MLX Audio 0.6.12 runtime and the 2B checkpoint, reuse them.
Otherwise, run this setup once from the repository root.

```sh
uv venv --python 3.12 .venv-mlx
uv pip install --python .venv-mlx/bin/python 'mlx-audio==0.6.12'
export ROOMKIT_MLX_AUDIO_PYTHON="$PWD/.venv-mlx/bin/python"
uvx --from huggingface-hub hf download mlx-community/cohere-transcribe-2.0-6bit \
  --revision 5084d9c8cb806833dbd92568fb333dfb12a4c49a
```

Keep `ROOMKIT_MLX_AUDIO_PYTHON` set when using your own interpreter. Install
RoomKit's small local voice detector once if it isn't cached.

```sh
uv run --python 3.12 --no-project --with 'roomkit>=0.124' python -m roomkit.local_models download ten-vad
```

Start the full-screen demo from the repository root.

```sh
./examples/roomkit_astra.sh
```

Try “Ouvre Chrome, va sur roomkit.live et clique sur Build Your First Agent.”
The launcher uses `--desktop --full-screen --full-duplex --provider astra`.
The default reasoning effort is `low` for quick interaction. Try
`./examples/roomkit_astra.sh --effort medium` to compare. The `Cohere · local` line measures transcription after speech detection.
The `Astra` response line measures the remaining wait after RoomKit starts its
turn, excluding gesture time. When a preview is reused, `head start` measures
how early that request started. The two lines refer to the same request
number. Discarded requests can still be billed, even if no usage arrives.

The launcher prefers adjacent `roomkit` and `roomkit-providers` checkouts
with the observation and OCR APIs. Otherwise it installs the pinned source
revisions from GitHub. A first run may need to compile native dependencies.
Request numbers count generations in the session. RoomKit reports uncached
input, output and cache reads separately when the provider supplies them.
The turn summary shows total generation time, tool calls and rounds. Compare repeated
runs of the same task and verify the final screen before counting a success.

### How the agent chooses a target

On speech and after actions, the Astra demo selects a frame for RoomKit's
`VideoPipeline`. Apple Vision reads text on the Mac while Accessibility
lists visible Dock apps. The model gets the screenshot with a bounded list
of untrusted labels. For example, it can call
`computer_double_click_mouse(target="42.2")` for `[42.2] "RBC"`.
The index keeps native handles and target coordinates local. Before
dispatch it checks the current Dock identity or compares the text region
with the latest capture. The native mouse checks the target again during
the gesture. A changed view invalidates its identifiers. An expired target
requests a fresh view without clicking. A matching patch cannot prove the
meaning of a control or the outcome of the action.

Small or stylized text can be misread. The full image and the existing
label, Dock and coordinate arguments remain available. A missing or late
analysis omits its labels. If a post-action capture times out, the previous
view expires. The agent can request another capture with `computer_screen`.
The [demo adapter](../examples/live_views.py) connects RoomKit's
`VideoPipeline` to `roomkit_tools.DesktopViews`. Alternative vision providers
can return `metadata["blocks"]` with text and top-left `[x, y, width, height]`
rectangles in display-image pixels.

### Following a known path

Astra can give the Mac several named targets in one tool call. For example,
“Ouvre Finder, va dans Documents puis ouvre le dossier RBC” can produce

```python
computer_click_mouse(
    dock_app="Finder",
    then=[{"label": "Documents", "clicks": 1}, {"label": "RBC", "clicks": 2}],
)
```

In Finder icon view, a named double-click can target a folder or file
even when OCR misses the text below the icon. For a PDF such as
`2025FR.pdf`, the name `2025FR` also works if unambiguous. A partial
name such as `2025` does not match that file. The driver checks the
visible icon against Finder's filename and file URL on every lookup.

The host waits for the complete call. It validates up to eight follow-up
clicks before starting. After each gesture it looks for the next exact,
unique label in new frames from the local stream. Single characters and
repeated keys are allowed, for example on a calculator. When OCR misses a
label, the host can resolve a unique visible control in the focused window
via macOS Accessibility. It checks the application and the native hit before
each click. Intermediate frames stay
on the Mac. The next model request carries the gesture receipts and the
latest available observation.

For example, with Apple Calculator visible and ready for a new calculation,
Astra can enter “42 plus 42” with one tool call.

```python
computer_click_mouse(
    label="4",
    then=[{"label": key, "clicks": 1} for key in ["2", "+", "4", "2", "="]],
)
```

Each repeated digit gets a fresh hit test. On a French Mac the native
driver can identify the `+` and `=` buttons even though Accessibility
calls them “Ajouter” and “Égale”. Check the displayed result after the
sequence. To test button resolution without moving the pointer, put
Calculator in front in basic mode and run the following in the Python
test environment. Set the variable to the app's localized name.

```sh
ROOMKIT_TEST_CALCULATOR=Calculatrice python -m pytest -q tests/python/test_native_computer.py -k calculator
```

A missing or ambiguous label, changed target, different application or new
speech stops the sequence. If you say “ouvre le PDF de 2025” without an
exact filename, Astra can inspect the folder before choosing the file.
Look for `Local ·` as gestures happen and `Local sequence` for the total.
An incomplete sequence returns the remaining steps. If a label lookup
times out, the trace gives the step number and last lookup issue without
printing the requested label. If the model stops
without recovering, the bubble and room history report an interruption.
A sent gesture still needs a visual check of its effect.

### Scrolling and selecting files

On the full display, `computer_scroll(x=740, y=420, delta_y=-6)` moves
the pointer over the area and scrolls down six lines. Positive values
scroll up. Use a point inside the intended pane. This works independently
of window inspection. Dragging still requires an inspected window and its
original image coordinates.

To select five adjacent files in a list, click the first and call
`computer_press_key(key="down", modifiers=["shift"], repeat=4)`.
The host accepts up to 16 repetitions of Shift plus an arrow, rechecks
the window before every key and stops if focus changes. `keys_sent`
counts keyboard inputs. Check the selection on the final image.
The Astra demo keeps the full accessibility tree local for keyboard
receipts accompanied by a new display image. An explicit window
inspection can still provide text. When a new foreground window is still
loading, the host can retry the pre-input read once on the same window.
A failed keyboard dispatch is never automatically replayed.

### What runs in Rust

`NativeScreen`, `DesktopViews`, `ClickSequence`, `NativeCursor` and `CursorStatus` live in
`roomkit-tools-computer-use`. The Python package exposes them via PyO3.
The separate `roomkit-providers-apple-vision` crate implements the Rust
`VisionProvider` contract. Python's `AppleVisionOCR` calls that provider.
Rust owns the streams, OCR session, frame counters, labels, target checks
and overlay protocol. Its embedded macOS helpers use ScreenCaptureKit,
Vision and AppKit via the Xcode command line tools. See the
[native host examples](../crates/roomkit-tools-computer-use/README.md#reuse-the-cursor-in-another-host).

### Speech and steering

RoomKit's local audio backend feeds TEN-VAD and the offline MLX recognizer.
Each `TEN-VAD · speech start` triggers a screen capture. During a new command
a second TEN-VAD detector listens for a short pause (80 ms). Cohere decodes
that first phrase locally while the main detector keeps listening. If a
screen is ready, the demo can start **one provisional Astra request** with
the text and the screen. The preview stays outside the room. It cannot
trigger a tool or display a reply. A spoken correction during an active
agent turn uses the normal steering path.

After 420 ms of silence, Cohere transcribes the whole utterance. RoomKit
builds the authoritative request. The demo reuses the pending stream only
if the full requests match, including instructions, conversation, transcript,
tools and screen. A correction like “Documents… non, plutôt Images” discards
the first plan. Only the final request can move the pointer. Empty speech
and stop commands discard any pending preview.

Compare the same command with `./examples/roomkit_astra.sh --final-only`
to skip the early decode and request. This also keeps provisional text local.

The RoomKit `Agent` uses OpenAI Responses with one tool
call at a time. One call can include a sequence of clicks. Only the newest
observation accompanies the next request.
The conversation keeps text and tool results. Screenshots stay out of its
stored history. Spoken “Stop” ends the session locally.

Try “Ouvre Finder et va dans Documents.” While the agent works, add
“Puis va dans RBC.” RoomKit delivers the follow-up to the running agent
along with the earlier request and tool results. A correction such as
“Non, va dans Images” changes what the agent should do next. The agent
checks the latest screen before continuing.

Speech pauses the next gesture and interrupts pointer motion. During
planning the demo holds the new first-word frame locally until Cohere
returns text. If the transcript is empty and the display size is unchanged,
the running request can still use its original visual IDs. The host checks
the current Dock or pixels and the native target before clicking. A real
correction replaces the observation and cancels any pending gesture based
on the old request. A gesture that already reached the Mac can have taken effect.

Check for `Listening · Mac desktop · FULL SCREEN`. The
[ScreenCaptureKit helper](../crates/roomkit-tools-computer-use/src/screen.swift) starts local
capture when the demo launches. It keeps the latest frame in memory, at
up to six frames per second and 1568 pixels on the longest side. Other
displays and covered windows are outside this view.

**No frame goes to the model at startup or on an idle timer.** The
terminal reports each main-display capture prepared for the model.

- `Screen · speech` captures the latest frame as speech begins. With Astra
  the frame waits locally for a nonempty transcript. A provisional transcript
  can send that frame even if the final transcript ends up empty.
- `Screen · after …` shows the result of each input. The model can request
  a fresh frame with `computer_screen`, logged as `Screen · requested`.
  It can also inspect a selected window for a closer view.
- When the assistant finishes, local capture continues. No further
  images are sent until another speech event or tool request. Background
  speech can trigger detection. Stopping screen sharing ends the session.

## Use a realtime voice provider

The browser and window-only demos default to Gemini Live 1. In these modes
the voice provider receives microphone audio. For window-only vision, set
`GEMINI_API_KEY` and use the following command.

```sh
uv run --no-project --isolated --with '.[roomkit]' \
  --with 'roomkit[local-audio,webrtc-aec,realtime-gemini]>=0.124' \
  --with 'google-genai>=3.7,<4' --with pillow \
  python examples/roomkit_realtime_browser.py --provider gemini --desktop --vision --full-duplex
```

Add `--full-screen` to this command for the previous Gemini desktop experience.
Keep `--provider gemini` explicit. For [OpenAI Realtime](realtime-browser.md),
use `--provider openai` with its dependencies.

## Point and click with the real mouse

**Full-screen mode runs the model's mouse and keyboard actions without
asking for confirmation.** The model interprets the request, chooses the
tools and checks the next screen. It can misunderstand speech or choose
the wrong target. Watch the pointer, use a low-risk workspace and press
Ctrl+C to stop. New speech interrupts ongoing gestures. Moving the mouse
yourself or pressing Esc during a gesture can also stop it. Delivered
input cannot be undone by ending the session.

- `computer_click_mouse` moves the real pointer and clicks once. It accepts
  a visible control label, a Dock app name or a point on the screen.
  `computer_move_mouse` only points.
- In Finder, try “Clique sur Documents, puis ouvre le dossier RBC.”
  A single click selects Documents in the sidebar. Once the folder is
  visible, `computer_double_click_mouse(label="RBC")` moves the pointer
  once and sends both clicks in one call. It also accepts screen coordinates.
  Look for `mouse_double_click` and check the new Finder view. If only one
  click went through, the log shows `partial` and the bubble says
  “Un seul clic envoyé.”
- For “Clique sur Build Your First Agent”, the model can call
  `computer_click_mouse(label="Build Your First Agent")`. The Mac locates
  the visible link, checks what is under its center and moves the real mouse.
  The log shows `label at (x,y)` in desktop points. A failed label lookup
  never clicks coordinates supplied alongside it.
- `refreshed` means the demo returned a new observation. If a label lookup
  failed or the window changed before input, no click or keystroke was sent.
  The model can use the new screen to find the target without a separate
  `computer_screen` call. The bubble reports the problem if the agent
  finishes without recovering. `sent` means the input reached the driver.
  Check the new screen for the actual outcome.
- For a target without a usable label, the Gemini demo uses a [normalized coordinate system](https://ai.google.dev/gemini-api/docs/generate-content/computer-use)
  from 0 to 999 on each axis. The host converts the point to image pixels.
  For a 1512 × 982 image, (500, 500) becomes (756, 491). Astra and OpenAI
  Realtime accept image pixels directly. Look for `pixel (x,y)` in the terminal.
- To open an app, the model can pass `dock_app` alone. If the icon is
  missing, the host finds a matching window or launches the exact installed
  app. A relative click such as “Clique à droite de Spotify” requires a
  visible neighbour. If an app appears twice in the Dock, opening it uses
  the one running copy when possible. Relative gestures still require a
  unique anchor. Missing neighbours never trigger a launch.
- `browser_read` and `computer_current_window` keep the main display as the
  visual reference. Use `computer_inspect_window` for a window-local image,
  for example before dragging.
- Keyboard tools can use the foreground window directly. An explicit
  window version still has to match. Each action returns an updated view.

Look for `computer_click_mouse · sent` and `mouse_click` for a physical
click. The host reports launches separately. The [full-screen
instructions](../examples/live_desktop.py) ask the model to act silently
and briefly report the observed result.

## Play music

Try one sentence, “J’aimerais écouter Muse sur Spotify, tu peux le mettre
s’il te plaît ?” The model can open Spotify, click Search, type “Muse”
and press Return to search before starting playback. It decides which
steps are needed from what it sees.
There is no artist, app or click sequence programmed into this example.
The host can show that a gesture was sent. It cannot verify the sound
coming from your speakers.

After typing, `text observed` means the field contains the requested text.
If the log says `text unconfirmed`, the bubble reports “Saisie non vérifiée.”
The tool asks the model to inspect the field before submitting. Neither
status proves that the app ran a search or started playback.

For Return, look for `computer_press_key · sent` and `Return` on the same
line. Check the next screen for search results. If the Mac cannot identify
the focused control, the bubble shows “Champ actif introuvable.” The
tool tells the model to locate and click the field before trying again.

## Open an app and verify the result

The model is instructed to use tools silently and answer in one short
sentence after checking the result. Ask for a description when you want
more detail. The model chooses the words and the tools.

In **window-only mode** (`--desktop` without `--full-screen`), try these
requests with a visible app running under Python.

1. “Ouvre RoomKit Assistant.”
2. “Regarde la fenêtre devant moi.”
3. “Va dans les profils d’agents.”

`app_open` looks for a matching visible app or an exact window title
under a runtime such as Python. This handles development builds without
an installed app bundle. The host brings the selected window forward,
checks that it is in front and returns its current controls and, with
vision, a fresh image. A request for another observation uses
`computer_current_window`. Keep sensitive windows out of the foreground.
With `--vision` alone, the Dock and the rest of the screen stay outside
the window image.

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

In full-screen mode the model browses in the visible browser on your
Mac. In window-only mode it can also open a public website in a temporary
Chrome profile with `browser_open`.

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

For OpenAI Realtime, use `OPENAI_API_KEY`, replace `realtime-gemini` with
`realtime-openai`, drop the `google-genai` dependency and add `--provider openai`.
For text-only observation,
omit `--vision`, `--full-screen` and `--with pillow`. This keeps accessible
controls, typing, keyboard shortcuts, scrolling and window placement available.
Scrolling uses a local capture to determine pixel scale.

## Follow the pointer

Astra streams text into the bubble. It has no speaker output. With Gemini
Live and OpenAI Realtime, RoomKit keeps the microphone, transcripts
and tool calls active and mutes the outgoing audio before playback. The
realtime provider still generates audio and may bill for it. Add `--speak`
to hear the voice as well.

The bubble and status badge use the rounded macOS system font when
available. For simple actions the model is asked to give just the outcome.
If a physical click fails or the next screen cannot be shared, the
bubble marks the result as unverified. This affects the captions only.

The bubble reveals the reply as text arrives. Longer replies scroll within
four lines. It clears when you speak again or after a short reading pause.
The panel ignores clicks and respects Reduce Motion. The terminal keeps
the final text unless you pass `--no-transcript`. Use `--no-cursor` to hide
both the pointer and bubble. Keep one text display visible with Astra.

The agent pointer starts in the center of the active display and stays
there until the first action with a target position. Its nonactivating
macOS panel ignores clicks. For real mouse gestures it follows the
system pointer. Other window actions leave the system pointer in place.
Its label follows connection, listening, speech
detection, thinking, tool activity, confirmation, refusal and actual audio
playback. The agent's pointer moves to targets reported by the native
driver, follows posted drag events and stays at the last target between
actions. Actions without target coordinates only change the label.
The pointer can lag input and does not certify success.

## How an action reaches the Mac

- `app_list` searches installed names. A query also returns matching visible
  windows. In window-only mode, if no existing window matches, `app_open`
  can launch an exact installed name. The host waits briefly for a window. When no window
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
- In window-only mode the [spoken order checks](../examples/live_orders.py) recognize common
  French requests for a click, drag, window placement, Return or a deletion
  key. The host asks about inferred gestures, unclear app names, selected
  shortcuts and sensitive text entries. An answer only applies to the same
  target and arguments on the next turn within 30 seconds. A different
  Dock item or window invalidates the answer. Speech recognition and the
  rules can miss a request or mistake a description for a command.
  A shortcut or control can still affect data, other apps and services.
  macOS permissions and the native driver's protected-field checks apply.
- In window-only mode, optional `--jev` sends the transcript and proposed action, potentially
  including typed text, to TypeSafe. Add `typesafe` to the RoomKit extras
  and set `TYPESAFE_API_KEY` for this option. A high risk score or unavailable
  check blocks the proposal. See [audio and tool diagnostics](realtime-browser.md#what-the-terminal-shows).

The [desktop tools](../examples/live_desktop.py) use the same Rust
[window driver](../crates/roomkit-tools-computer-use/README.md) as the
[local form exercise](../examples/roomkit_native_actions.py). Apps differ
in their accessibility support. The driver cannot guarantee delivery to
every control, a hidden window or a system permission dialog.
