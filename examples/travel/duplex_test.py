"""Exercise Qt, RoomKit and the Rust Gemini Duplex client against a local peer."""

import asyncio
import base64
import json

import websockets
from PySide6.QtWidgets import QPushButton, QTabBar
from roomkit.voice.realtime import MockRealtimeTransport
from roomkit_providers.realtime.gemini import GeminiLiveConfig, GeminiLiveProvider

from .duplex import MODEL, PROMPT, Board, DuplexView, call
from .pages import WELCOME


async def receive(ws):
    while True:
        event = json.loads(await ws.recv())
        if event["event_type"] != "input.audio.append" or any(base64.b64decode(event["data"])):
            return event


async def until(ready):
    for _ in range(500):
        if ready():
            return
        await asyncio.sleep(0.01)
    raise AssertionError("No expected Qt or transport update within five seconds")


async def exercise(wire):
    connections = asyncio.Queue()

    async def serve(ws):
        connections.put_nowait(ws)
        await ws.wait_closed()

    view = DuplexView(True)
    view.show()
    board = Board(view, wire)
    await board.display(WELCOME, initial=True)
    view.idle()
    transport = MockRealtimeTransport()
    async with asyncio.timeout(20), websockets.serve(serve, "127.0.0.1", 0) as server:
        url = f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}/live"
        provider = GeminiLiveProvider(
            GeminiLiveConfig(
                model=MODEL,
                base_url=url,
                api_key="test-only",
            )
        )
        assert provider.full_duplex
        task = asyncio.create_task(call(board, provider, transport))
        view.begin(task)
        try:
            ws = await connections.get()
            create = await receive(ws)
            assert create["model"] == MODEL and create["store"] is False
            assert create["generation_config"]["thinking_level"] == "low"
            assert create["system_instruction"] == PROMPT
            assert {t["name"] for t in create["tools"]} == {"show_ui", "update_ui"}
            assert "$ref" not in json.dumps(create["tools"])

            async def send(kind, **values):
                await ws.send(json.dumps({"event_type": kind, **values}))

            async def tool(cid, name, **args):
                await send("function_call", call_id=cid, name=name, arguments=args)

            await send("interaction.created", interaction_id="trip-test")
            await until(lambda: view.session)
            assert view.field.isEnabled()
            view.area.findChildren(QPushButton, "pick")[0].click()
            first_click = view.events.get_nowait()
            view.events.put_nowait(first_click)
            await until(lambda: board.buffered)
            await tool("welcome", "show_ui")
            clicked = await receive(ws)
            assert clicked["call_id"] == "welcome" and "Rome" in clicked["result"]["answer"]
            await tool("again", "show_ui")
            duplicate = await receive(ws)
            assert duplicate["call_id"] == "again" and duplicate["is_error"]
            assert not view.field.isEnabled()

            periods = {
                "photo": "rome",
                "place": "Rome",
                "title": "Quand veux-tu partir ?",
                "advice": "En hiver, profite des illuminations.",
                "facts": WELCOME.facts.model_dump(),
                "choices": [
                    {"photo": "rome_hiver", "title": "Hiver", "detail": "Décembre"},
                    {"photo": "rome_terrasse", "title": "Printemps", "detail": "Avril"},
                ],
            }
            await tool("seasons", "update_ui", **periods)
            await until(lambda: view.revision == 2)
            assert view.nodes["photo0"]["url"] == "asset://roomkit/rome_hiver"
            view.field.insert("Nous serons ")
            await send("output.transcript.start", transcript_id="a", source="model")
            await send("output.transcript.delta", transcript_id="a", text="En hiver…")
            await until(lambda: "En hiver…" in view.status.text())
            assert not transport.sent_audio
            spoken = b"\xf0\x07" * 480
            await send("output.audio.append", data=base64.b64encode(spoken).decode())
            await until(lambda: transport.sent_audio)
            await send("output.transcript.start", transcript_id="u", source="user")
            await send("output.transcript.delta", transcript_id="u", text="Plutôt au printemps")
            await until(lambda: "printemps" in view.status.text())
            await transport.simulate_client_audio(view.session, b"\x00\x08" * 480)
            pcm = await receive(ws)
            assert pcm["event_type"] == "input.audio.append" and pcm["data"]
            await send("output.transcript.stop", transcript_id="u")
            await send("output.transcript.stop", transcript_id="a")

            # Neither a late click nor a malformed correction can steal this reply.
            view.events.put_nowait(first_click)
            await tool("bad", "update_ui", **(periods | {"photo": "file:///tmp/image"}))
            bad = await receive(ws)
            assert bad["call_id"] == "bad" and bad["is_error"] and view.revision == 2
            board.wait_seconds = 0.15
            await tool(
                "party",
                "update_ui",
                **(
                    periods
                    | {
                        "title": "Combien serez-vous ?",
                        "photo": "rome_terrasse",
                        "facts": periods["facts"] | {"period": "Avril"},
                        "choices": [{"photo": "duo", "title": "Deux", "detail": "À deux"}],
                    }
                ),
            )
            superseded = await receive(ws)
            assert superseded["call_id"] == "seasons"
            assert superseded["result"] == {"status": "replaced"}
            assert view.revision == 3 and view.field.isEnabled()
            # Taking time to decide leaves both the draft and the buttons usable.
            waiting = await receive(ws)
            assert waiting["call_id"] == "party" and waiting["result"] == {"status": "displayed"}
            # Only the provider's PCM should play, once. Captions and tool
            # notifications must never produce speech on the client.
            assert b"".join(chunk for _, chunk in transport.sent_audio) == spoken
            board.wait_seconds = 14
            await tool("collect", "show_ui")
            await until(lambda: board.pending and not board.pending.done())
            assert view.field.text() == "Nous serons "
            view.field.insert("quatre.")
            view.send.click()
            reply = await receive(ws)
            assert reply["call_id"] == "collect" and not board.buffered
            assert reply["result"]["answer"] == "Nous serons quatre."
            await tool(
                "plan",
                "update_ui",
                **(
                    periods
                    | {
                        "title": "Rome en famille",
                        "choices": [],
                        "facts": periods["facts"] | {"travellers": "4 personnes"},
                        "itinerary": [
                            {"photo": "rome", "title": "Jour 1", "detail": "Explorer le Forum."},
                            {"photo": "rome_pont", "title": "Jour 2", "detail": "Longer le Tibre."},
                        ],
                    }
                ),
            )
            await until(lambda: view.revision == 4)
            assert view.nodes["facts:0:value"]["text"] == "## Avril"
            assert view.nodes["facts:1:value"]["text"] == "## 4 personnes"
            view.area.findChild(QTabBar).setCurrentIndex(1)
            assert view.events.empty()
            view.mic.click()
            assert transport.calls[-1].args["muted"]
            view.mic.click()
            assert not transport.calls[-1].args["muted"]
            view.hands_free.click()
            assert (await receive(ws))["event_type"] == "interaction.complete"
            await send("interaction.completed", usage={"total_audio_seconds": 5})
            await asyncio.gather(task, return_exceptions=True)
            assert task.cancelled()
            assert board.pending.done() and transport.calls[-1].method == "close"
            print("OK • Gemini Duplex • Audio simultané, fiches, clics, saisie et raccrochage")
        finally:
            if not task.done():
                task.cancel()
            await asyncio.gather(task, return_exceptions=True)
            if not task.cancelled() and task.exception():
                print("Call failed", repr(task.exception()))
            view.close()
