# Talk to a browser with RoomKit

Ask a realtime voice model to open a public site, follow a link, read a page
and answer follow-up questions. One RoomKit session stays connected
until you stop it. The model chooses the steps and replies in French.
Read the [animated captions](voice-desktop.md#follow-the-pointer) by the
pointer or add `--speak` to hear the answers as well. The [example host](../examples/roomkit_realtime_browser.py) controls
which steps can reach the [native driver](../crates/roomkit-tools-computer-use/README.md).

The agent cursor stays visible throughout the conversation and shows speech
and tool activity. To control other apps and personal windows, see
[Control a Mac by voice](voice-desktop.md). The `--live` commands below
stay limited to browser tools.

## Run on macOS

Use Python 3.12 or later, uv, the Rust toolchain and Xcode command line tools.
Allow microphone access. To read, click and scroll in a managed browser, install
Google Chrome in `/Applications` and grant the terminal Accessibility and Screen
Recording access for Chrome window titles and captures.

The example defaults to Gemini Live 1. For OpenAI Realtime, set
`OPENAI_API_KEY` in the environment. From the repository root, run

```sh
uv run --no-project --isolated --with '.[roomkit]' \
  --with 'roomkit[local-audio,webrtc-aec,realtime-openai,typesafe]>=0.124' \
  python examples/roomkit_realtime_browser.py --provider openai --live --full-duplex
```

Wait for `Listening · browser only`. Start with a direct request. Chrome can be closed.

1. “Ouvre le site roomkit.live et lis-moi la page.”
2. “Ouvre la documentation et lis-moi les premiers titres.”
3. “Quels navigateurs sont installés sur mon Mac ?”
4. “Ouvre roomkit.live dans Safari.”
5. “Stop.”

The host uses `browser_open` for a fresh Chrome profile. It accepts either
`roomkit.live` or `https://roomkit.live/`. For a named browser, `browser_list`
filters the applications installed on the Mac and `browser_launch` asks macOS
to open the selected browser, optionally with a homepage. This can open a
**personal browser profile**. With `--live` alone, the assistant can only
read and control temporary Chrome. To ask “Ouvre mon navigateur existant et
dis-moi ce que tu vois”, start a [desktop session](voice-desktop.md#describe-a-browser-you-already-have-open)
with `--desktop --vision`. Only the temporary browser closes on exit.

For Google, try “Va sur Google, cherche RoomKit Live, clique sur le résultat
officiel, dis-moi quand tu es arrivé et explique-moi ce que fait RoomKit.”
You may need to handle a consent or verification page in the temporary
window. Ask the assistant to read the results again afterwards. Google can
also open a link in another window, which the driver cannot follow.
Use Ctrl+C in the terminal to stop independently of speech.

For Gemini Live 1, set `GEMINI_API_KEY` for a paid Gemini API project.
This example also enables images.
Omit `--vision` and `--with pillow` for text observations only.

```sh
uv run --no-project --isolated --with '.[roomkit]' \
  --with 'roomkit[local-audio,webrtc-aec,realtime-gemini,typesafe]>=0.124' \
  --with 'google-genai>=3.7,<4' --with pillow \
  python examples/roomkit_realtime_browser.py --provider gemini --live --vision --full-duplex
```

- Omit `--live` and `--vision` to preview proposed actions. Preview still
  connects the model and microphone. It never launches Chrome.
- Set `TYPESAFE_API_KEY` and add `--jev` to either command for extra checks.
  The `typesafe` dependency alone leaves Jev off.
- Use `--model` and `--voice` to override the defaults. Gemini uses
  `gemini-live-1` and `Fola`. OpenAI uses RoomKit's default model and `alloy`.
- `--no-cursor` hides the native pointer and caption bubble. A cursor mark indicates
  where the input went. Only a later observation can show what changed.
- Use `--allow-host docs.example.org` for each additional trusted hostname.
  The defaults are `www.google.com`, `roomkit.live` and `www.roomkit.live`.
  “Ouvre example.org” grants that exact homepage. If the model inferred
  the hostname or browser, it asks first. Reply “oui” on the next turn
  within 30 seconds. The host checks public DNS answers before opening
  a new site. For managed Chrome the site and its public `www` counterpart
  are then approved for this session. Other redirect targets need approval.

For the single-request demo with local Apple speech recognition and no
model key, see [Ask for RoomKit Live in French](../crates/roomkit-tools-computer-use/README.md#ask-for-roomkit-live-in-french).

## What the terminal shows

The live instructions tell the model to act on the Mac using its tools and
verify the result. The terminal shows final user and assistant transcripts
when the provider supplies them, plus the tool name, time and outcome.
A successful request can look like

```text
You · "Ouvre le site roomkit.live et lis-moi la page."
browser_open · https://roomkit.live · ok · 2537 ms · https://www.roomkit.live
browser_read · ok · 52 ms · https://www.roomkit.live
```

- Use `--no-transcript` to hide both speakers' text in the terminal, including
  the partial stop command. The caption bubble remains visible. Tool logs can still show hostnames. The example writes no audio
  or transcript file. Treat terminal scrollback as private.
- If you see `blocked`, read the reason on that line. With `--jev`, look for
  the scores immediately above it. Try the first command without `--jev` to
  test just the voice and browser connection.
- A `Speaker underrun` means the playback buffer ran out of samples.
  It does not report the outcome of a tool. The demo buffers 240 ms of
  audio before playback. Try `--prebuffer-ms 360` for a bursty connection,
  or 120 for lower startup latency.

## Echo cancellation and interruptions

Both providers use local WebRTC AEC3 by default. RoomKit's `LocalAudioBackend`
feeds the audio played by the speakers to the canceller as a reference.
It processes microphone audio at the same 24 kHz rate before sending it to
the voice provider. One canceller stays active across turns. The startup
line shows the echo and playback settings. RoomKit mutes playback by
default. The provider can still generate and charge for response audio.

- With `--speak --full-duplex`, try asking for a long description and interrupting
  with “Résume en une phrase”. The mic stays open while the assistant speaks.
  If the first words of an interruption get lost, lower the speaker volume
  or use headphones. Omit this flag to mute the mic during playback if the
  assistant hears itself.
- RoomKit handles timing automatically by default. If you have measured the
  speaker-to-mic delay, use `--aec-delay-ms` with that value in milliseconds
  (1–500). Zero restores automatic timing.
- With headphones, `--no-aec` lets you run without the `webrtc-aec` extra.
  Otherwise a missing WebRTC dependency stops startup before the mic opens.
  Echo cancellation runs locally. The voice provider still receives mic audio.

## Trace a request

The example borrows the idea of a single speaking model with separate,
bounded checks from [Freefall Live](https://github.com/walidboulanouar/freefall/blob/4ddb9ab5ba59b7576f63ae4d8a7423344bd25bee/README.md#live-mode-preview).
Its [decision backends](https://github.com/walidboulanouar/freefall/blob/4ddb9ab5ba59b7576f63ae4d8a7423344bd25bee/README.md#L357)
include Jev. This demo uses RoomKit's own voice, tool and classifier APIs.

| Step | Responsible component | What happens |
| --- | --- | --- |
| Hear the request | `LocalAudioBackend` and `RealtimeVoiceChannel` | The provider hears the microphone and streams transcripts and audio back. RoomKit plays audio only with `--speak`. RoomKit provider callbacks track user speech and tool calls in arrival order. |
| Choose a step | OpenAI Realtime or Gemini Live | The model emits a typed tool call. The host waits up to four seconds for a final user transcript and never treats assistant speech as user input. |
| Find a target | [Browser](../examples/live_browser.py) | `browser_search` opens a Google query. `browser_open` opens a hostname. Each starts a disposable Chrome profile. The host binds one uniquely titled window. |
| Inspect | [Page parser](../examples/native_browser.py) | `browser_read` returns the observed origin, a version, up to 1,800 characters and 18 HTTPS links with row numbers. Advance `offset` or `link_offset` to read more. Nested frames and browser controls are omitted from text. |
| Decide | Host and optional Jev | `browser_follow` requires a row from the last batch and its version. The host checks the destination, rejects common risky labels and resolves the real label before asking Jev. |
| Act and observe | Rust `NativeDriver` | After the check, the host inspects again before clicking or scrolling. A changed page or new user turn cancels the old proposal. The model gets fresh observations and is instructed to verify the destination before announcing arrival. |
| Continue | Same session | The next question can refer to the last page. A new top-level search or open replaces the previous window. The terminal prints tool names, status and elapsed milliseconds. |

The optional `JevClassifier` sends three questions together before each
action. The demo requires at least 0.8 probability for both an addressed
request and a relevant step, and at most 0.2 for risk. These are example
thresholds. For a homepage, a fresh confirmation of the same target can
resolve uncertain intent. The risk check still runs. An unavailable check,
invalid score or excess risk blocks the action even after confirmation. Jev also
enables `check_page`, which estimates support for a yes/no question in the
first 1,800 characters. Always verify the site from the actual origin.
The model has no tool to approve its own exception.

The browser serializes access, including image capture. With SDKs exposing
`tool_concurrency`, all its tools also share a RoomKit `ExclusiveToolGroup`.
`tool_invalidation` marks pending reads and checks stale after writes. On
RoomKit 0.124 the host lock and version checks still apply. Nothing can
take back results already delivered or input already posted. Each new
utterance permits up to eight proposed actions for one minute.

## Data and limits

- The selected realtime provider receives live audio, tool arguments and
  page excerpts. Google receives search queries. With `--jev`, TypeSafe
  receives the final request and proposed action, including the target.
  A page check sends its question, origin and excerpt.
- `--vision` can send the **entire temporary Chrome window**, including its
  toolbar and embedded content. The host samples at most once a second for
  ten seconds after a request or successful tool result. It sends changed
  JPEGs up to 960 × 720 with a timestamp. Scrolling needs a local capture
  for pixel scale even when image sharing is off.
- Use public pages only. The host checks requested origins and withholds
  observations from unapproved destinations. Chrome can still load redirects
  or subresources. An ordinary link can have side effects. There is no
  arbitrary typing, raw click coordinate, account, form or shell tool.
- A user transcript beginning with “stop”, “arrête” or “annule” ends the
  session even when partial. Speech detection depends on the provider.
  This example has no global keyboard shortcut or automatic mouse takeover.

Run the offline tests with the normal project checks or, from a checkout, run

```sh
uv run --no-project --isolated --with '.[roomkit]' --with 'roomkit>=0.124' \
  python -m unittest discover -s tests/python -p 'test_roomkit_*browser.py'
```

They use the real RoomKit channel, simulated provider events and a fake
window. They require no microphone, network service credentials or browser.
