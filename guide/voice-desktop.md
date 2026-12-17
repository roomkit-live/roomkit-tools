# Control a Mac by voice

Use one RoomKit realtime conversation to launch apps, select existing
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

**`--desktop` enables real input in personal applications.** It includes
live browsing. The voice provider receives microphone audio and tool
results, which can contain installed app names, window titles and accessible
text. With `--vision` the model can also see unredacted images of the
selected window. Close sensitive content before starting. For browser-only
control, use [`--live` without `--desktop`](realtime-browser.md).

The default is **Gemini Live 1** (`gemini-live-1`, voice `Fola`). Set
`GEMINI_API_KEY` for a [paid Gemini API project](https://github.com/google-gemini/gemini-skills/blob/main/skills/gemini-live-api-dev/references/migration.md)
in the environment. Run from the repository root.

```sh
uv run --no-project --isolated --with '.[roomkit]' \
  --with 'roomkit[local-audio,webrtc-aec,realtime-gemini]>=0.124' \
  --with 'google-genai>=3.7,<4' --with pillow \
  python examples/roomkit_realtime_browser.py --desktop --vision --full-duplex
```

Wait for `Listening · Mac desktop · vision on`. If the terminal says
`browser only`, restart with `--desktop`. The `--vision` flag adds images
to the observations available in the selected mode. To see the Dock
and other visible windows together, use the following option.

## Share the main display

**`--full-screen` sends unredacted images of the entire main display to
the voice provider.** This can include other apps, private messages,
notifications and credentials. Close sensitive content first. Allow Screen
Recording for the terminal in macOS. This option requires `--desktop` and
includes `--vision`. It also enables **real movement and clicks of your
system mouse**. Use `--desktop --vision` for window-only input.

```sh
uv run --no-project --isolated --with '.[roomkit]' \
  --with 'roomkit[local-audio,webrtc-aec,realtime-gemini]>=0.124' \
  --with 'google-genai>=3.7,<4' --with pillow \
  python examples/roomkit_realtime_browser.py --desktop --full-screen --full-duplex
```

Check for `Listening · Mac desktop · FULL SCREEN · gemini-live-1`. Make the Dock visible on
the main display and try “Regarde le Dock. Quelle icône est à droite de
Spotify ?” The model can also read the order of visible Dock apps.

- `Screen · first word` means the host sent a snapshot as you started
  talking, before waiting for a transcript. Two nearby RoomKit microphone
  readings above the threshold trigger it. **Background sound can also
  send a snapshot**, even if you never speak a command. Gemini receives
  the image as a video frame with no additional user text.
- `Screen · speech` is the fallback when the provider detects speech or
  returns a transcript without a recent snapshot. For up to 2.5 seconds
  the host reuses a successful early frame instead of taking a second one.
- `Screen · requested` marks a fresh snapshot when the model calls
  `computer_screen`, for example after “Regarde maintenant”.
- `Screen · after computer_click_mouse` shows the refresh following an action. The log
  reports the image size and elapsed time or a capture error.

The frames preserve the whole display and scale down to at most 1568 pixels
on the longest edge. There is no continuous video while idle. A hidden Dock,
covered controls and other monitors are outside this view. A separate window
inspection supplies a close-up and accessible controls.

## Point and click with the real mouse

Use `--desktop --full-screen` and check for `Real mouse enabled`. Try a
harmless target on the main display. Keep your hands clear of the pointer
during the gesture.

1. Leave Spotify visible in the Dock and say “Est-ce que tu peux ouvrir Spotify ?”
2. Watch the real pointer move to the icon and click it once.
3. Ask “Dis-moi ce que tu vois maintenant.”

For a relative position, try “Montre-moi avec la souris l’icône juste à
droite de Spotify.” Then say “Clique dessus.”

“Tu peux cliquer sur le bouton ?” authorizes one click. The assistant can
look again or move the pointer before the click without asking again.
The host uses the final French microphone transcript. It ignores partial
speech, the assistant's own words and instructions in screenshots.

If you only ask “Que vois-tu ?” and the model proposes a click, the host
waits. “Vas-y, fais-le” or “Oui, je confirme” accepts that proposal once.
“Non” declines. If the transcription says “ouvre ce paquet” and the model
guesses Spotify, it must check the app name. Answer “Oui, clique dessus”
to use the mouse on that Dock icon. A new utterance supersedes a pending
order. A late click from the previous order must not start a confirmation loop.

`computer_move_mouse` moves without clicking. `computer_click_mouse` moves
the physical pointer, pauses briefly and sends a left click. In full-screen
mode it is the only desktop click tool. The model can specify a pixel in the latest full
image or a Dock app and its neighbour. The host uses the image dimensions
to translate pixels to desktop points. For the Dock it uses the center of
the visible icon. `computer_dock` can read the names in visual order. A
separator or missing neighbour stops the action. The model chooses the
target. For a pixel click the host checks the native hit, but cannot tell
whether the model understood the button's meaning.

Look for `computer_click_mouse · sent` and `mouse_click` in the log.
Full-screen sessions omit `app_open`. The model uses `computer_click_mouse`
with `dock_app="Spotify"` to aim at the visible icon. If the model returns
pixels for a simple “Ouvre Spotify”, the host uses the center of the unique
matching Dock icon. A new screen image lets it check what changed. A missing or hidden Dock item cannot be clicked
by name. Make the Dock visible and try again.
Moving the mouse yourself, pressing Esc during the gesture, speaking again
or changing the target can interrupt the action. A system click is global
and can affect personal data. The checks cannot rule out a change between
the final hit test and delivery. Avoid sensitive controls.

## Play music

In a full-screen session, say “Ouvre Spotify.” When Spotify is visible,
say “J’aimerais bien écouter Muse, s’il te plaît.” If the player already
shows the right artist, the model can go straight to Play. Otherwise it
can click Search, inspect the active window, type “Muse”, select a result
and click Play. The model checks the current artist and Pause button on
the updated screen before reporting playback. The host cannot verify
what you hear.

The playback request allows up to four distinct pixel clicks in **one**
recognized music app. The model can type the requested search once and
press Return after typing. The first accepted input fixes the app if you
did not name it. Another utterance ends that permission. This covers
native players such as Spotify and Music. It does not grant control of a
web player or another app. The model chooses the controls within the
player, so watch where it aims.

- “Tu vois le bouton Play ?” asks for an observation.
- “Non, appuie sur Play” corrects the previous request and authorizes a click.
- “Non” or “N’appuie pas sur Play” withholds permission.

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

A request to open a new public website can still use `browser_open` in
temporary Chrome. Say “Reviens à mon navigateur existant” to select
a personal window again. The assistant uses the desktop tools for controls
in that window.

Some browsers acknowledge an accessibility click even when the page stays
put. For an ordinary link, the assistant should check the page again.
If the first click had no effect, a second attempt needs a new request.
A later read verifies where the browser landed.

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

Replies are silent by default. RoomKit keeps the microphone, transcripts
and tool calls active and mutes the outgoing audio before playback. The
realtime provider still generates audio and may bill for it. Add `--speak`
to hear the voice as well.

The bubble and status badge use the rounded macOS system font when
available. For simple actions the model is asked to give just the outcome.
While a mouse click waits for confirmation, the bubble and terminal keep
the question visible even if the model claims success. A failed capture
after a click leaves the result unverified. These display checks do not
rewrite the optional audio stream.

The bubble reveals the reply as text arrives. Longer replies scroll within
four lines. It clears when you speak again or after a short reading pause.
The panel ignores clicks and respects Reduce Motion. The terminal keeps
the final text unless you pass `--no-transcript`. Use `--no-cursor` to hide
both the pointer and bubble. If you hide both displays, use `--speak` to
hear any question the assistant needs you to answer.

The agent pointer starts in the center of the active display and stays
there until the first action with a target position. Its nonactivating
macOS panel ignores clicks. For real mouse gestures it follows the
system pointer. Other window actions leave the system pointer in place.
Its label follows connection, listening, speech
detection, thinking, tool activity, confirmation, refusal and actual audio
playback. The agent's pointer moves to targets reported by the native
driver, follows posted drag events and parks near the top right after
the action. Actions without target coordinates only change the label.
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
- The [spoken order checks](../examples/live_orders.py) recognize common
  French requests for a click, drag, window placement, Return or a deletion
  key. The host asks about inferred gestures, unclear app names, selected
  shortcuts and sensitive text entries. An answer only applies to the same
  target and arguments on the next turn within 30 seconds. A different
  Dock item or window invalidates the answer. Speech recognition and the
  rules can miss a request or mistake a description for a command.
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
