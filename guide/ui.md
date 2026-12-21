# Agent-composed views with A2UI

Give an agent a small vocabulary for laying out a view. It chooses the content,
controls and grouping that fit the current request. The Rust session checks the
layout and produces [A2UI 1.0 messages](https://a2ui.org/concepts/messages/).
The application draws them and decides who may reply.

## Try it

From a checkout with Python 3.12 or later, install the example in its own environment.

```sh
uv venv --python 3.12 target/ui-demo
uv pip install --python target/ui-demo/bin/python '.[roomkit]' PySide6-Essentials qasync
target/ui-demo/bin/python ../roomkit-examples/python/desktop/ui/roomkit_ui.py
```

The offline example uses a scripted RoomKit agent. Pick a walk, optionally set
a departure time, pace and coffee break, then switch between the route and
packing tips. The final button closes the view. Use `--test` for
an offscreen run. Add `--wire` to print A2UI messages, including your replies.

To have a model design a new layout, use an OpenAI-compatible endpoint that
supports tool calling. The endpoint receives the prompt and submitted answers.
Set `OPENAI_BASE_URL` (ending in `/v1`), `OPENAI_MODEL` and, if needed,
`OPENAI_API_KEY` for that endpoint.

```sh
uv pip install --python target/ui-demo/bin/python 'roomkit[vllm]>=0.124'
target/ui-demo/bin/python ../roomkit-examples/python/desktop/ui/roomkit_ui.py --live \
  --prompt 'Build an interactive packing list for a rainy weekend. Show what is missing after I choose.'
```

The example's `Screen` adapter asks the model for a short `title` and an ordered
list of widgets on each screen, plus the revision after the first click. It
converts the title to a heading, omits free-form `text` from the model's
choices, hides images until a photo catalog is available and sets `replace: true` on updates. The native tools described below
also support plain text and targeted edits.
If a turn ends without a new view, **Réessayer** asks the agent for another
layout. The demo keeps your previous selection and sends no duplicate click.

## Plan a trip by voice

[Voyages](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/ui/roomkit_travel.py) is a French-language conversation.
Use the Qt setup and model endpoint above. The photo cards and keyboard work
without a microphone. To enable local speech input, install the audio dependencies
and download the French recognizer once.

```sh
uv pip install --python target/ui-demo/bin/python 'roomkit[local-audio,vllm]>=0.124' sherpa-onnx
target/ui-demo/bin/python -m roomkit.local_models download zipformer-fr-kroko-2025-08-06
target/ui-demo/bin/python ../roomkit-examples/python/desktop/ui/roomkit_travel.py --live
```

Choose a picture, type a reply or press the microphone and speak. After a pause
the app sends the transcript. Press the microphone again to cancel. On macOS,
the system voice Amélie reads the question and a short suggestion. Use
`--mute` to start silently. **Mains libres** starts a conversation that opens
the microphone after spoken questions. Turn it off to stop. It also stops on
loss of focus, an unanswered 30-second listening window or the final itinerary.
The microphone stays closed at launch. Audio is processed locally. The configured
model receives selected options and text, including speech transcripts.
Use a local endpoint to keep those on this machine. Use `--wire` only when
it is appropriate to print replies.

Try “Je voudrais partir à Rome en hiver avec ma famille”. Add a duration,
budget or interests in the same sentence to skip questions. Switch between days
locally and ask for a change using the same input. Plans are model suggestions.
The example has no travel search or booking capability.

The host opens an immediate welcome view with `show_ui`. After that the agent
picks the next question, advice, photos, choices, summary and itinerary.
[TravelTool](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/ui/travel/pages.py) gives the model a small schema for
these decisions and translates its answer to one full `update_ui` per reply.
The Rust session validates the component tree and button actions. The Qt
theme places captions over the images and keeps the current reply field visible.
RoomKit supplies the agent, microphone capture, voice activity detection and
Kroko transcription. No voice model is needed for the scripted offscreen check.

```sh
target/ui-demo/bin/python ../roomkit-examples/python/desktop/ui/roomkit_travel.py --test
```

### Gemini Live Duplex

For simultaneous speech, use the same Qt environment from [Try it](#try-it)
with the Rust `roomkit-providers` wheel and RoomKit's local audio backend.
This mode needs no local language model, recognizer or system voice.

```sh
uv pip install --python target/ui-demo/bin/python 'roomkit[local-audio,webrtc-aec]>=0.124' 'roomkit-providers>=0.1.0'
target/ui-demo/bin/python ../roomkit-examples/python/desktop/ui/roomkit_travel.py --gemini
```

Set `GEMINI_API_KEY` or `GOOGLE_API_KEY`, or enter a key in the masked field
for one call. **Démarrer l’appel** opens the microphone and connects to Google.
Gemini receives your audio, submitted replies and the text descriptions of
the photo catalog. The photos stay on the device. The microphone button
mutes your input. The session continues and silence still counts toward
[session time](https://aistudio.google.com/docs/live-api/duplex#websocket-keepalive).
Use **Raccrocher** to end the call. You can still browse the last itinerary.
A new call starts with a fresh trip.

Try “Je voudrais partir à Rome cet hiver”. While the guide speaks, say
“Finalement, plutôt au printemps, on sera quatre”. You can also click or type
when the agent opens a question. The guide asks Gemini to speak French.
Google [optimizes Duplex for English](https://aistudio.google.com/docs/live-api/live-interactions#voice-options),
so French voice quality can vary.

The guide asks one short question and leaves the details on screen. The
session uses [low background reasoning](https://aistudio.google.com/docs/live-api/live-interactions#thinking-level).
The prompt controls speaking style and asks Gemini to stay silent during
tool calls and pauses. The app plays Gemini's audio directly. Captions
are displayed as text and never sent to the local speech synthesizer.

[The example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/ui/travel/duplex.py) connects a RoomKit
`RealtimeVoiceChannel` to `gemini-live-duplex-1`, with WebRTC echo cancellation.
The agent calls `show_ui` to listen for a welcome selection and `update_ui` to
replace the card. Each call can return a click or typed reply while audio keeps
flowing. A new card ends the previous wait with `replaced`. The Rust UI session
rejects stale actions. To keep [tool calls short](https://aistudio.google.com/docs/live-api/live-interactions),
after 14 seconds the tool returns only `displayed`. The prompt asks Gemini
to renew `show_ui` silently. The card stays active. A reply made between calls waits for the
next UI tool call. Voice remains available throughout.

For an offline check, use a local WebSocket peer and simulated audio. This
exercises the native provider, RoomKit, Qt and A2UI without a Google key.
Add `--wire` to print the A2UI messages and submitted replies.

```sh
uv pip install --python target/ui-demo/bin/python 'websockets>=14.2'
target/ui-demo/bin/python ../roomkit-examples/python/desktop/ui/roomkit_travel.py --test-gemini
```

## Give an agent a view

Create a fresh session per room, agent and viewer. Share it between the
capabilities you want to enable. Only the host chooses the surface ID.

```python
from uuid import uuid4

from roomkit import Agent
from roomkit_tools import DismissUi, ShowUi, UiSession, UpdateUi

ui = UiSession(uuid4().hex)
agent = Agent("concierge", provider=provider, tools=[ShowUi(ui), UpdateUi(ui), DismissUi(ui)])
```

Rust hosts can register `roomkit_tools_roomkit::ShowUi::new(ui.clone())`,
`UpdateUi::new(ui.clone())` and `DismissUi::new(ui.clone())` over the same
`roomkit_tools_ui::UiSession`. In either language the model gets a short status
and revision. Forward the successful call's `structured_content["data"]["messages"]`
to the intended renderer in revision order. The [Qt example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/ui/roomkit_ui.py)
does this locally with an `ON_TOOL_CALL` hook. RoomKit may retain structured tool
results in conversation history. Do not use these views to collect secrets.

| Tool | Arguments | Effect |
| --- | --- | --- |
| `show_ui` | `components` | Open one view with a root named `root`. |
| `update_ui` | `revision`, `components`, optional `replace` | Set `replace: true` for a complete new screen. The default patches nodes by ID. |
| `dismiss_ui` | `revision` | Delete the view and invalidate its buttons. |

Use the revision in the latest successful result or form reply, including when
the user answers aloud. A stale update or dismissal leaves the view unchanged
and reports its current revision. Check that the request still applies to that
view before retrying.

For example, an agent might call `show_ui` with this layout.

```json
{
  "components": [
    {"id": "where", "kind": "text_field", "label": "Destination"},
    {"id": "go", "kind": "button", "label": "Compare routes", "fields": ["where"]}
  ]
}
```

For `show_ui` and `update_ui` with `replace: true`, list up to 63 components
without an explicit `root`. Rust creates a column with the top-level components
in the supplied order. Children of groups appear only inside their group.

For a custom layout, include a node named `root` and link all other components
from it. The model can compose `column` and `row` with ordered `children`, `card` with
one `child`, `text` with plain `text`, and `text_field`, `check_box`, `choice_picker`
and `button` with a `label`. Put the question in the picker's own `label`.
If the label is missing in a fresh automatic column, Rust can reuse a short
single-line `## ` heading directly before the picker at the top level.
Patches and nested controls always need an explicit label.
A button lists the input IDs to submit in `fields`. Omission
means no fields. Rust supplies all bindings and the button's event name.
The Qt renderer uses local widgets for 12 components in the
[Basic catalog](https://a2ui.org/concepts/catalogs/#the-basic-catalog).
It styles whole headings (`#`, `##`) and bold labels (`**label**`) with native
fonts. It displays other text literally and loads no remote assets.

### Local images

An `image` node takes a host asset key and an accessible description.
For example, `{"kind":"image","id":"cover","asset":"rome","description":"Colosseum at dusk"}`
produces an A2UI `Image` with `url` set to `asset://roomkit/rome` and `fit` set to
`cover`. Keys use 1–64 ASCII letters, digits, underscores or hyphens.
The Rust layer rejects URLs and paths. The host resolves these identifiers
against its own allowlist, with the description as fallback.
The travel example limits the model to [20 local photos](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/ui/travel/photos/README.md).
For other destinations it can use general travel imagery. Add a matching JPEG
and a description in [catalog.json](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/ui/travel/photos/catalog.json)
to offer a new photo.

## Compose an interactive result

For example, the following `update_ui` arguments create a summary, two pages
and a choice the user can submit. Only the button starts another agent turn.

```json
{
  "revision": 1,
  "replace": true,
  "components": [
    {"kind": "text", "id": "title", "text": "# Two days in Québec"},
    {"kind": "metrics", "id": "facts", "items": [
      {"label": "Dates", "value": "June 1–2", "icon": "calendar"},
      {"label": "Group", "value": "4 people", "icon": "person"}
    ]},
    {"kind": "tabs", "id": "days", "tabs": [
      {"title": "Day 1", "child": "old_town"},
      {"title": "Day 2", "child": "river"}
    ]},
    {"kind": "details", "id": "old_town", "items": [
      {"label": "Morning", "value": "Walk along the ramparts", "icon": "location"},
      {"label": "Afternoon", "value": "Explore the Old Port", "icon": "star"}
    ]},
    {"kind": "details", "id": "river", "items": [
      {"label": "Morning", "value": "Cycle along the river", "icon": "location"}
    ]},
    {"kind": "choice_picker", "id": "pace", "label": "Walking pace",
     "options": ["Relaxed", "Brisk"]},
    {"kind": "button", "id": "change", "label": "Adjust itinerary", "fields": ["pace"]}
  ]
}
```

| Agent input | Renderer behavior |
| --- | --- |
| `metrics` | Rust builds a row of 1–4 cards with icons, labels and values. Qt wraps the row on narrow screens. |
| `details` | Rust builds a card with 1–8 labeled rows, icons and dividers. |
| `tabs` | Each of 1–10 tabs references a separate child by ID. Switching tabs is local and keeps field values. |
| `choice_picker` | Show 2–12 distinct choices. The reply is a string array, initially empty. Set `multiple` to true to allow several choices. |

`metrics` and `details` are tool shortcuts. Rust emits standard `Row`, `Column`,
`Card`, `Text`, `Icon` and `Divider` nodes. Icons are limited to `calendar`,
`person`, `payment`, `location`, `home`, `star`, `check` and `info` (default).
Item labels allow 96 UTF-8 bytes, metric values 64, detail values 512,
tab titles 64 and individual choices 80.

## Handle the next turn

1. Authenticate the viewer and route the renderer's `action` to their original session.
2. Call `reply = await ui.accept_action(message)`. For the example above the result
   could be `{"button":"go","revision":1,"fields":{"where":"Québec"}}`.
3. Pass the reply as untrusted user data on a new turn. A click grants no
   permissions. Keep tool routing and approvals under host control.
4. For a new screen, call `update_ui` with the current revision and a complete
   list. The following example replaces the destination form after the click.

```json
{
  "revision": 1,
  "replace": true,
  "components": [
    {"id": "summary", "kind": "text", "text": "Québec"},
    {"id": "walks", "kind": "button", "label": "Explore walks"}
  ]
}
```

For a small edit to the original form, omit `replace`. For example,
`{"revision":1,"components":[{"id":"go","kind":"button","label":"Compare again","fields":["where"]}]}`
changes only the button. To add or remove nodes in a patch, include their
parent's new child list. A replacement must define every referenced component.
Both modes retain entered values for fields with the same ID and type.
Changing a picker's options or selection mode resets its selection. An
invalid call leaves the layout and revision unchanged. Resend the complete
correction at the same revision.

One reply is accepted per revision. Duplicates, unknown buttons, foreign
surfaces, invalid fields and stale revisions fail. Use [ask_user](agents.md#asking-the-person)
when a tool should wait for a reply in the same turn.

This first version keeps state in memory. It assumes ordered delivery to one
renderer and has no reconnect or replay protocol. Use a new session if delivery
is lost. Layouts are bounded to 64 model nodes, eight levels and 64 KiB of
serialized messages per operation. IDs use 1–48 ASCII letters, digits, hyphens
or underscores. Text and reply fields allow 2048 UTF-8 bytes each, labels 128.
