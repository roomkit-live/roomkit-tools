"""The actual RoomKit agent and OpenAI wire, with private devices and HTTP replaced."""

import asyncio
import base64
import json
import os
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock, call, patch

import httpx2
from roomkit import RoomKit
from roomkit.voice import AudioFrame
from roomkit.voice.pipeline.vad import VADEvent, VADEventType

EXAMPLES = Path(__file__).resolve().parents[2] / "examples"
with patch.object(sys, "path", [str(EXAMPLES), *sys.path]):
    import live_astra
    import live_desktop
    import roomkit_realtime_browser as demo


class Selection(unittest.TestCase):
    def parse(self, *flags, key="offline"):
        with (
            patch.object(sys, "argv", ["demo", "--desktop", "--full-screen", *flags]),
            patch.object(sys, "platform", "darwin"),
            patch.object(demo.importlib.util, "find_spec", return_value=True),
            patch.dict(os.environ, {"OPENAI_API_KEY": key, "GEMINI_API_KEY": "other"}),
            patch.object(demo, "run", new_callable=AsyncMock) as run,
        ):
            demo.main()
            return run.await_args.args[0]

    def test_default_and_explicit_providers(self):
        args = self.parse("--full-duplex")
        self.assertEqual((args.provider, args.effort, args.speak), ("astra", "low", False))
        self.assertEqual(self.parse("--effort", "medium").effort, "medium")
        self.assertEqual(self.parse("--provider", "gemini").provider, "gemini")
        self.assertEqual(self.parse("--provider", "openai").provider, "openai")

    def test_never_switch_to_a_cloud_microphone(self):
        with patch.object(sys, "stderr"), patch.dict(os.environ, {}, clear=True):
            with self.assertRaises(SystemExit):
                self.parse(key="")
            with self.assertRaises(SystemExit):
                self.parse("--speak")
            with self.assertRaises(SystemExit):
                self.parse("--jev")


class AstraTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.enterContext(patch.dict(os.environ, {"OPENAI_API_KEY": "offline"}))
        self.host = demo.Browser(cursor=False)
        self.host.cursor = Mock()
        self.mouse = Mock()
        self.mouse.perform = AsyncMock(return_value={"sent": "mouse_click", "verified": False})
        self.mouse.dock_items = AsyncMock(
            return_value={
                "axis": "horizontal",
                "items": [{"application": "Google Chrome", "target_id": "chrome", "running": True}],
            }
        )
        self.mouse.label_target = AsyncMock(
            return_value={"application": "Google Chrome", "target_id": "link", "point": [668, 661]}
        )
        self.enterContext(patch.object(live_desktop, "NativeMouse", return_value=self.mouse))
        desktop = demo.Desktop(self.host, full_screen=True)
        desktop.screen = Mock()
        desktop.screen.frame.side_effect = [(bytes([i]), 1512, 982) for i in range(10)]
        self.chat = demo.Conversation(self.host, live=True, desktop=desktop, log_transcript=False)
        self.requests = []
        self.answers = []
        self.planner = live_astra.Astra(
            self.chat, demo.ASTRA_MODEL, "low", transport=httpx2.MockTransport(self.answer)
        )
        self.addAsyncCleanup(self.planner.close)
        self.kit = await self.enterAsyncContext(RoomKit())
        await live_astra.attach_agent(self.kit, self.chat, self.planner)
        self.vad = Mock()
        self.stt = AsyncMock()
        self.turns = live_astra.LocalTurns(self.kit, self.chat, self.planner, self.stt, self.vad)
        self.addAsyncCleanup(self.turns.close)

    async def answer(self, request):
        self.requests.append((request.url.path, json.loads(request.content)))
        item = self.answers.pop(0)
        if callable(item):
            item = await item()
        if isinstance(item, str):
            item = {
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": item}],
            }
        else:
            item = {
                "type": "function_call",
                "call_id": f"call{len(self.requests)}",
                "name": item.pop("tool", "computer_click_mouse"),
                "arguments": json.dumps(item),
            }
        return httpx2.Response(200, json={"status": "completed", "output": [item]})

    def speech(self, event):
        self.vad.process.return_value = VADEvent(type=event, audio_bytes=b"private voice!")
        self.turns.audio(SimpleNamespace(id="local"), AudioFrame(b"mics"))

    async def command(self, text):
        self.stt.transcribe.return_value = SimpleNamespace(text=text)
        self.speech(VADEventType.SPEECH_START)
        await self.chat.screen_task
        prior = self.turns.tasks.copy()
        self.speech(VADEventType.SPEECH_END)
        async with asyncio.timeout(5):
            await asyncio.gather(*(self.turns.tasks - prior))

    async def test_one_current_frame_per_round_and_no_audio_on_the_wire(self):
        self.answers = [{"dock_app": "Chrome"}, {"label": "Build Your First Agent"}, "Lien ouvert."]
        self.assertFalse(self.requests)
        # Cohere rendered the English word "Build" as "Bid" in a French replay.
        await self.command("Ouvre Chrome et clique sur Bid Your First Agent.")
        self.assertEqual(len(self.requests), 3)
        first = self.requests[0][1]
        self.assertIn("Bid Your First Agent", json.dumps(first["input"]))
        self.assertIn("libellé exact visible", first["instructions"])
        self.mouse.label_target.assert_awaited_once_with("Build Your First Agent")
        self.assertEqual(self.stt.transcribe.await_args.args[0].sample_rate, 16000)
        self.assertEqual(
            self.mouse.perform.await_args_list, [call("chrome", True), call("link", True)]
        )
        self.assertEqual(self.host.cursor.caption, ("Lien ouvert.", True))
        self.answers = ["Oui."]
        await self.command("Tu le vois ?")
        self.assertEqual(len(self.requests), 4)
        for index, (path, body) in enumerate(self.requests):
            self.assertEqual(path, "/v1/responses")
            self.assertEqual(body["model"], "gpt-6.3-astra")
            self.assertEqual(body["reasoning"], {"effort": "low"})
            self.assertFalse(body["parallel_tool_calls"])
            self.assertFalse(body["store"])
            self.assertNotIn("app_open", [tool["name"] for tool in body["tools"]])
            self.assertNotIn("input_audio", json.dumps(body))
            self.assertNotIn(base64.b64encode(b"private voice!").decode(), json.dumps(body))
            images = [
                part["image_url"]
                for item in body["input"]
                if isinstance(item.get("content"), list)
                for part in item["content"]
                if part["type"] == "input_image"
            ]
            self.assertEqual(
                images, ["data:image/jpeg;base64," + base64.b64encode(bytes([index])).decode()]
            )
        self.assertIn("Ouvre Chrome", json.dumps(self.requests[-1][1]["input"]))
        self.assertIsNone(self.planner.image)
        self.assertEqual(self.chat.status(False), "idle")

    async def test_capture_failure_does_not_reuse_the_pre_click_image(self):
        self.chat.desktop.screen.frame.side_effect = [(b"old", 1512, 982), OSError()]
        self.answers = [{"dock_app": "Chrome"}, "Chrome est ouvert."]
        await self.command("Ouvre Chrome.")
        self.assertEqual(len(self.requests), 2)
        self.assertNotIn("input_image", json.dumps(self.requests[-1][1]))
        self.assertEqual(self.host.cursor.caption, ("Clic envoyé, écran indisponible.", True))

    async def test_astra_can_open_a_finder_directory_in_one_call(self):
        self.mouse.double_click = AsyncMock(
            return_value={"sent": "mouse_double_click", "verified": False}
        )
        self.answers = [{"tool": "computer_double_click_mouse", "label": "RBC"}, "Dossier ouvert."]
        await self.command("Double-clique sur RBC.")
        self.assertEqual(len(self.requests), 2)
        tools = {item["name"]: item for item in self.requests[0][1]["tools"]}
        self.assertIn("computer_double_click_mouse", tools)
        self.mouse.label_target.assert_awaited_once_with("RBC")
        self.mouse.double_click.assert_awaited_once_with("link")
        self.mouse.perform.assert_not_awaited()
        self.assertIn("mouse_double_click", json.dumps(self.requests[1][1]["input"]))

    async def test_empty_or_stop_stays_local(self):
        await self.command("")
        self.assertEqual(self.chat.status(False), "idle")
        await self.command("Stop.")
        self.assertTrue(self.chat.stopped.is_set())
        self.assertFalse(self.requests)

    async def test_new_speech_cancels_inflight_request(self):
        sent = asyncio.Event()

        async def delayed():
            sent.set()
            await asyncio.Event().wait()

        self.answers = [delayed, "Bonjour."]
        first = asyncio.create_task(self.command("Ouvre le navigateur."))
        await asyncio.wait_for(sent.wait(), 5)
        await self.command("Bonjour")
        with self.assertRaises(asyncio.CancelledError):
            await first
        self.mouse.perform.assert_not_awaited()
        self.assertEqual(self.host.cursor.caption, ("Bonjour.", True))

    async def test_new_speech_stops_the_pointer_before_the_next_gesture(self):
        moving = asyncio.Event()

        async def move(*args):
            moving.set()
            await asyncio.Event().wait()

        self.mouse.perform.side_effect = move
        self.answers = [{"dock_app": "Chrome"}]
        first = asyncio.create_task(self.command("Ouvre Chrome."))
        await asyncio.wait_for(moving.wait(), 5)
        await self.command("Stop.")
        await asyncio.gather(first, return_exceptions=True)
        self.mouse.stop.assert_called()
        self.mouse.perform.assert_awaited_once()
        self.assertEqual(len(self.requests), 1)
        self.assertTrue(self.chat.stopped.is_set())
        self.assertIsNone(self.host.cursor.caption)
