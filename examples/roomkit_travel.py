"""A conversation in photos. See guide/ui.md for the model and local voice setup."""

from __future__ import annotations

import argparse
import asyncio
import json
import os
import sys
from uuid import uuid4

import qasync
from PySide6.QtWidgets import QApplication
from roomkit import (
    Agent,
    ChannelCategory,
    HookExecution,
    HookTrigger,
    InboundMessage,
    RoomKit,
    TextContent,
    WebSocketChannel,
)
from roomkit.providers.ai import AIResponse, AIToolCall, MockAIProvider
from roomkit_tools import UiSession
from roomkit_ui import provider
from travel.pages import SYSTEM, WELCOME, TravelTool, response


async def connect(kit, tool, model, show):
    agent = Agent(
        "guide",
        provider=model,
        tools=[tool],
        system_prompt=SYSTEM,
        temperature=0.35,
        max_tool_rounds=3,
    )
    channel = WebSocketChannel("traveller")
    kit.register_channel(channel)
    kit.register_channel(agent)
    await kit.create_room(room_id="trip")
    await kit.attach_channel("trip", "traveller")
    await kit.attach_channel("trip", "guide", category=ChannelCategory.INTELLIGENCE)

    @kit.hook(HookTrigger.ON_TOOL_CALL, execution=HookExecution.ASYNC)
    async def observe(event, _context):
        if event.is_error:
            print(event.result, file=sys.stderr)
        elif event.structured_content:
            show(event.structured_content["data"])


async def turn(kit, tool, answer):
    tool.ready = True
    await kit.process_inbound(
        InboundMessage(channel_id="traveller", sender_id="local", content=TextContent(body=answer)),
        room_id="trip",
    )


class TestModel(MockAIProvider):
    """Offline exercise of the same RoomKit tools and action loop."""

    async def generate(self, context):
        self.calls.append(context)
        message = context.messages[-1].content
        if isinstance(message, list):
            return AIResponse(content="D’accord.")
        if "Rome" in message:
            page = {
                "photo": "rome",
                "place": "Rome",
                "title": "Quand veux-tu partir ?",
                "facts": dict.fromkeys(("period", "duration", "travellers", "budget")),
                "advice": "En décembre, les lumières de la place d’Espagne valent le détour.",
                "choices": [
                    {"photo": "rome_hiver", "title": "Hiver", "detail": "Voir les illuminations"},
                    {"photo": "rome_terrasse", "title": "Printemps", "detail": "Dîner en terrasse"},
                ],
            }
        elif "décembre" in message:
            page = {
                "photo": "rome_hiver",
                "place": "Rome",
                "title": "Combien serez-vous ?",
                "advice": "Un atelier de cuisine se prête bien à une sortie en petit groupe.",
                "facts": {
                    "period": "Décembre",
                    "duration": "2 jours",
                    "travellers": None,
                    "budget": None,
                },
                "choices": [
                    {"photo": "duo", "title": "À deux", "detail": "En duo"},
                    {"photo": "famille", "title": "À quatre", "detail": "En famille"},
                ],
            }
        else:
            assert "À quatre" in message
            page = {
                "photo": "rome_hiver",
                "place": "Rome",
                "title": "Deux jours à Rome",
                "advice": "Je te propose un quartier par jour pour profiter des fêtes à pied.",
                "facts": {
                    "travellers": "4 personnes",
                    "duration": None,
                    "period": None,
                    "budget": None,
                },
                "itinerary": [
                    {
                        "photo": "rome",
                        "title": "Jour 1",
                        "detail": "Explorer le Forum et le Colisée.",
                    },
                    {
                        "photo": "rome_pont",
                        "title": "Jour 2",
                        "detail": "Longer le Tibre au couchant.",
                    },
                ],
            }
        call = AIToolCall(id=uuid4().hex, name="update_ui", arguments=page)
        return AIResponse(content="", finish_reason="tool_calls", tool_calls=[call])


async def check_capture():
    from roomkit.voice.capture import MockCaptureSource
    from travel.voice import capture

    mic = MockCaptureSource()
    task = asyncio.create_task(capture(mic))
    await asyncio.sleep(0)
    assert mic.started
    for _ in range(20):
        mic.feed(b"\x00\x04" * 320)
    for _ in range(60):
        mic.feed(bytes(640))
    assert await asyncio.wait_for(task, 3)
    assert not mic.started
    task = asyncio.create_task(capture(mic))
    await asyncio.sleep(0)
    task.cancel()
    await asyncio.gather(task, return_exceptions=True)
    assert not mic.started


async def exercise(view):
    from PySide6.QtWidgets import QPushButton, QTabBar

    await asyncio.sleep(0.05)
    assert all(not picture.isNull() for picture in view.assets.values())
    if view.revision == 1:
        view.area.findChildren(QPushButton, "pick")[0].click()
    elif view.revision == 2:
        assert view.nodes["photo0"]["url"] == "asset://roomkit/rome_hiver"
        view.field.setText("Deux jours en décembre.")
        view.send.click()
    elif view.revision == 3:
        assert not view.field.text()
        view.area.findChildren(QPushButton, "pick")[1].click()
    else:
        assert view.revision == 4 and not view.field.text()
        assert [view.nodes[f"facts:{i}:value"]["text"] for i in range(3)] == [
            "## Décembre",
            "## 2 jours",
            "## 4 personnes",
        ]
        tabs = view.area.findChild(QTabBar)
        tabs.setCurrentIndex(1)
        assert view.events.empty() and tabs.currentIndex() == 1
        view.accept()


async def conversation(args, view):
    session = UiSession(uuid4().hex)
    tool = TravelTool(session)
    model = TestModel() if args.test else provider(True)

    def show(data):
        if args.wire:
            for message in data["messages"]:
                print(json.dumps(message, ensure_ascii=False))
        tool.revision = data["revision"]
        view.render(data)

    async with RoomKit() as kit:
        await connect(kit, tool, model, show)
        initial = await session.call("show_ui", {"components": WELCOME.components(1)})
        view.show()
        show(initial["data"])
        while view.isVisible():
            if args.test:
                await exercise(view)
            message = await view.events.get()
            if message is None:
                return
            if args.wire:
                print(json.dumps(message, ensure_ascii=False))
            reply = await session.accept_action(message)
            answer = response(view.nodes, reply)
            while view.isVisible():
                try:
                    await turn(kit, tool, answer)
                except Exception as error:
                    if args.test:
                        raise
                    print(error, file=sys.stderr)
                if view.revision > reply["revision"]:
                    break
                if args.test:
                    raise RuntimeError("Missing travel page")
                view.waiting.stop()
                view.status.setText("Je n’ai pas pu créer la fiche. Ton choix est conservé.")
                view.retry.show()
                if await view.events.get() != "retry":
                    return
                view.retry.hide()
                view.status.setText("Je reprends ton voyage…")
                answer = f"Reprends ma réponse et appelle update_ui pour la suite. {answer}"


async def main(args):
    if args.gemini or args.test_gemini:
        from travel.duplex import run

        await run(args)
        return

    from travel.view import TravelView

    if args.test:
        await check_capture()
    view = TravelView(not args.test, not args.test and not args.mute)
    work = asyncio.create_task(conversation(args, view))
    view.finished.connect(lambda *_: work.cancel() if not args.test else None)
    try:
        await work
    except asyncio.CancelledError:
        if view.isVisible():
            raise
    finally:
        view.stop_voice()
        if view.recording:
            await asyncio.gather(view.recording, return_exceptions=True)
        await view.voice.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--live", action="store_true", help="Use the configured vLLM endpoint")
    mode.add_argument("--test", action="store_true", help="Run the offline UI test")
    mode.add_argument("--gemini", action="store_true", help="Call Gemini Live Duplex via RoomKit")
    mode.add_argument("--test-gemini", action="store_true", help="Run a local Duplex peer and Qt")
    parser.add_argument("--mute", action="store_true", help="Start without spoken replies")
    parser.add_argument("--wire", action="store_true", help="Print A2UI messages and replies")
    args = parser.parse_args()
    if args.mute and (args.gemini or args.test_gemini):
        parser.error("--mute applies to local narration only")
    if args.test or args.test_gemini:
        os.environ["QT_QPA_PLATFORM"] = "offscreen"
    app = QApplication([sys.argv[0]])
    app.setQuitOnLastWindowClosed(False)
    qasync.run(main(args))
