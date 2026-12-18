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
        self.assertFalse(args.final_only)
        self.assertTrue(self.parse("--final-only").final_only)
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
        response = {"status": "completed", "output": [item]}
        if hasattr(self, "usage"):
            response["usage"] = self.usage
        if hasattr(self, "deltas"):
            events = [{"type": "response.output_text.delta", "delta": s} for s in self.deltas]
            events.append({"type": "response.completed", "response": response})
            return httpx2.Response(
                200,
                text="".join(f"data: {json.dumps(event)}\n\n" for event in events),
                headers={"content-type": "text/event-stream"},
            )
        return httpx2.Response(200, json=response)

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

    async def start_preview(self, text):
        self.speech(VADEventType.SPEECH_START)
        await self.chat.screen_task
        self.stt.transcribe.return_value = SimpleNamespace(text=text)
        self.vad.process.return_value = None
        self.turns.preview_vad = Mock()
        self.turns.preview_vad.process.return_value = VADEvent(
            type=VADEventType.SPEECH_END, audio_bytes=b"early audio!"
        )
        self.turns.audio(SimpleNamespace(id="local"), AudioFrame(b"mics"))
        await self.turns.preview
        self.turns.preview_vad.process.return_value = None

    async def finish_preview(self, text):
        self.stt.transcribe.return_value = SimpleNamespace(text=text)
        self.speech(VADEventType.SPEECH_END)
        async with asyncio.timeout(5):
            await asyncio.gather(*self.turns.tasks)

    async def test_preview_primes_astra_without_arming_a_mouse_click(self):
        self.answers = [{"dock_app": "Chrome"}, "Chrome ouvert."]
        await self.start_preview("Ouvre Chrome.")
        await self.planner.early.pending.first
        self.assertEqual(len(self.requests), 1)
        self.assertFalse(self.chat.pending)
        self.assertIsNone(self.host.cursor.caption)
        self.mouse.perform.assert_not_awaited()
        self.assertNotIn(base64.b64encode(b"early audio!").decode(), json.dumps(self.requests))
        await self.finish_preview("Ouvre Chrome.")
        self.mouse.perform.assert_awaited_once_with("chrome", True)
        self.assertEqual(len(self.requests), 2)
        self.assertIsNone(self.planner.early.pending)
        self.assertEqual(self.host.cursor.caption, ("Chrome ouvert.", True))
        self.answers = ["Oui."]
        await self.start_preview("Tu vois Chrome ?")
        await self.planner.early.pending.first
        self.assertIsNone(self.host.cursor.caption)
        await self.finish_preview("Tu vois Chrome ?")
        self.assertEqual(len(self.requests), 3)
        self.assertEqual(self.host.cursor.caption, ("Oui.", True))

    async def test_changed_final_discards_preview_before_any_action_or_history(self):
        self.answers = [{"label": "Documents"}, {"label": "Images"}, "Images ouvert."]
        await self.start_preview("Ouvre Documents.")
        await self.planner.early.pending.first
        await self.finish_preview("Ouvre Images.")
        self.mouse.label_target.assert_awaited_once_with("Images")
        self.assertEqual(len(self.requests), 3)
        for _, body in self.requests[1:]:
            self.assertIn("Ouvre Images.", json.dumps(body["input"]))
            self.assertNotIn("Documents", json.dumps(body["input"]))
        self.assertEqual(self.host.cursor.caption, ("Images ouvert.", True))

    async def test_second_pause_does_not_submit_another_preview(self):
        self.answers = ["Oui."]
        await self.start_preview("Tu vois Chrome ?")
        await self.planner.early.pending.first
        self.turns.preview_vad.process.return_value = VADEvent(
            type=VADEventType.SPEECH_END, audio_bytes=b"later audio!"
        )
        self.turns.audio(SimpleNamespace(id="local"), AudioFrame(b"mics"))
        await self.finish_preview("Tu vois Chrome ?")
        self.assertEqual(self.stt.transcribe.await_count, 2)
        self.assertEqual(len(self.requests), 1)

    async def test_new_view_invalidates_a_preview_even_when_speech_matches(self):
        self.answers = [{"label": "Documents"}, "La fenêtre a changé."]
        await self.start_preview("Ouvre Documents.")
        await self.planner.early.pending.first
        await self.chat.desktop.share_screen(self.chat.browser.turn, "requested")
        await self.finish_preview("Ouvre Documents.")
        self.mouse.perform.assert_not_awaited()
        self.assertEqual(len(self.requests), 2)
        self.assertEqual(self.host.cursor.caption, ("La fenêtre a changé.", True))

    async def test_failed_preview_does_not_block_the_final_request(self):
        async def fail():
            raise RuntimeError("private transport error")

        self.answers = [fail, "Oui."]
        await self.start_preview("Tu vois Chrome ?")
        await self.finish_preview("Tu vois Chrome ?")
        self.assertEqual(len(self.requests), 2)
        self.assertEqual(self.host.cursor.caption, ("Oui.", True))

    async def test_stop_discards_an_inflight_preview(self):
        started, cancelled = asyncio.Event(), asyncio.Event()

        async def pending():
            started.set()
            try:
                await asyncio.Event().wait()
            finally:
                cancelled.set()

        self.answers = [pending]
        await self.start_preview("Ouvre Chrome.")
        await asyncio.wait_for(started.wait(), 2)
        await self.finish_preview("Stop.")
        self.assertTrue(self.chat.stopped.is_set())
        self.assertTrue(cancelled.is_set())
        self.assertIsNone(self.planner.early.pending)
        self.mouse.perform.assert_not_awaited()

    async def test_streamed_preview_is_only_visible_after_the_final_transcript(self):
        self.deltas = ["Je ", "vois Chrome."]
        self.answers = ["Je vois Chrome."]
        await self.start_preview("Tu vois quoi ?")
        await self.planner.early.pending.first
        self.assertIsNone(self.host.cursor.caption)
        await self.finish_preview("Tu vois quoi ?")
        self.assertEqual(len(self.requests), 1)
        self.assertEqual(self.host.cursor.caption, ("Je vois Chrome.", True))

    async def test_preview_alone_cannot_commit_an_empty_turn(self):
        self.answers = [{"dock_app": "Chrome"}]
        await self.start_preview("Ouvre Chrome.")
        await self.planner.early.pending.first
        await self.finish_preview("")
        self.assertIsNone(self.planner.early.pending)
        self.assertFalse(self.chat.final.is_set())
        self.assertFalse(self.chat.pending)
        self.mouse.perform.assert_not_awaited()

    async def test_cached_input_accounted_for_separately(self):
        self.answers = ["Oui."]
        self.usage = {
            "input_tokens": 1100,
            "input_tokens_details": {"cached_tokens": 1000},
            "output_tokens": 8,
        }
        with patch("builtins.print") as log:
            await self.command("Tu me vois ?")
        line = next(c.args[0] for c in log.call_args_list if c.args[0].startswith("Astra ·"))
        self.assertIn("input_tokens=100 ", line)
        self.assertIn("cache_read_input_tokens=1000", line)
        self.assertIn("output_tokens=8", line)

    def finder_frames(self, labels):
        import io

        from PIL import Image
        from roomkit.video import VisionResult

        jpeg = io.BytesIO()
        Image.new("RGB", (100, 80), "white").save(jpeg, "JPEG")
        screen = self.chat.desktop.screen
        screen.frame.side_effect = None
        screen.frame.return_value = (jpeg.getvalue(), 100, 80)
        screen.sequence = 0

        async def fresh(after):
            self.assertEqual(screen.sequence, after)
            screen.sequence += 1
            return screen.frame()

        screen.fresh_frame = AsyncMock(side_effect=fresh)
        self.mouse.dock_items.return_value["items"][0].update(
            application="Finder", target_id="finder"
        )
        self.mouse.label_target.side_effect = live_desktop.UnsupportedResourceError("Missing")
        self.mouse.target = AsyncMock(return_value={"application": "Finder", "target_id": "row"})
        self.mouse.double_click = AsyncMock(return_value={"sent": "mouse_double_click"})
        self.planner.views.pipeline.process_vision = AsyncMock(
            side_effect=[
                VisionResult(
                    description="",
                    metadata={
                        "blocks": [{"text": label, "rect": [4, 5, 20, 14]} for label in group]
                    },
                )
                for group in labels
            ]
        )
        return screen

    async def test_named_clicks_follow_incoming_frames_without_another_model_request(self):
        screen = self.finder_frames([[], ["Loading"], ["Documents"], ["RBC"], ["2025.pdf"]])
        self.answers = [
            {
                "dock_app": "Finder",
                "then": [{"label": "Documents", "clicks": 1}, {"label": "RBC", "clicks": 2}],
            },
            "RBC ouvert.",
        ]
        await self.command("Ouvre Finder puis Documents puis RBC.")
        self.assertEqual(
            self.mouse.perform.await_args_list, [call("finder", True), call("row", True)]
        )
        self.mouse.double_click.assert_awaited_once_with("row")
        self.assertEqual(screen.fresh_frame.await_count, 4)
        self.assertEqual(len(self.requests), 2)
        final = json.dumps(self.requests[-1][1]["input"])
        self.assertEqual(final.count('"input_image"'), 1)
        self.assertIn("2025.pdf", final)
        self.assertIn("mouse_double_click", final)
        self.assertNotIn("Loading", final)

    async def test_continuation_timeout_keeps_last_frame_without_clicking_again(self):
        screen = self.finder_frames([[], ["Images"]])
        fresh = screen.fresh_frame.side_effect

        async def stream(after):
            if after == 1:
                raise TimeoutError
            return await fresh(after)

        screen.fresh_frame.side_effect = stream
        self.answers = [
            {"dock_app": "Finder", "then": [{"label": "Documents", "clicks": 1}]},
            "Dossier introuvable.",
        ]
        await self.command("Ouvre Finder et Documents.")
        self.mouse.perform.assert_awaited_once_with("finder", True)
        final = json.dumps(self.requests[-1][1]["input"])
        self.assertIn("sequence_stopped", final)
        self.assertIn("Images", final)
        self.assertIn("Accessibility target unavailable", final)

    async def test_partial_double_click_stops_before_next_visible_label(self):
        self.finder_frames([[], ["RBC"], ["2025.pdf"]])
        self.mouse.double_click.return_value = {"sent": "mouse_click", "error": "Partial."}
        self.answers = [
            {
                "dock_app": "Finder",
                "then": [{"label": "RBC", "clicks": 2}, {"label": "2025.pdf", "clicks": 2}],
            },
            "Clic incomplet.",
        ]
        await self.command("Ouvre RBC puis 2025.pdf.")
        self.mouse.double_click.assert_awaited_once_with("row")
        final = json.dumps(self.requests[-1][1]["input"])
        self.assertIn("sequence_stopped", final)
        self.assertIn("Partial.", final)

    async def test_missing_ocr_can_use_a_unique_ax_hit_in_the_same_app(self):
        self.finder_frames([[], [], ["RBC"], ["2025.pdf"]])
        self.mouse.label_target.side_effect = None
        self.mouse.label_target.return_value = {"application": "Finder", "target_id": "sidebar"}
        self.answers = [
            {
                "dock_app": "Finder",
                "then": [{"label": "Documents", "clicks": 1}, {"label": "RBC", "clicks": 2}],
            },
            "RBC ouvert.",
        ]
        await self.command("Ouvre Finder, Documents, RBC.")
        self.mouse.label_target.assert_awaited_once_with("Documents")
        self.assertEqual(
            self.mouse.perform.await_args_list, [call("finder", True), call("sidebar", True)]
        )
        self.mouse.double_click.assert_awaited_once_with("row")
        self.assertEqual(len(self.requests), 2)

    async def test_interrupted_path_cannot_announce_or_remember_success(self):
        self.finder_frames([[], ["Images"]])
        self.answers = [
            {
                "dock_app": "Finder",
                "then": [{"label": "Documents", "clicks": 1}, {"label": "RBC", "clicks": 2}],
            },
            "Le dossier RBC est ouvert.",
        ]
        self.chat.desktop.screen.fresh_frame.side_effect = [
            self.chat.desktop.screen.frame(),
            TimeoutError(),
        ]
        await self.command("Ouvre Finder puis Documents puis RBC.")
        self.assertIn("interrompue", self.host.cursor.caption[0])
        self.assertIn("remaining", json.dumps(self.requests[-1][1]["input"]))
        self.mouse.perform.assert_awaited_once_with("finder", True)
        self.planner.views.pipeline.process_vision.side_effect = None
        self.planner.views.pipeline.process_vision.return_value = None
        self.answers = ["Je vérifie."]
        await self.command("Où es-tu ?")
        history = json.dumps(self.requests[-1][1]["input"])
        self.assertNotIn("Le dossier RBC est ouvert.", history)
        self.assertIn("interrompue", history)

    async def test_keypad_keeps_repeated_one_character_labels_in_one_call(self):
        labels = ["1", "+", "6", "8", "="]
        self.finder_frames([[], *[[label] for label in labels], ["109"]])
        self.answers = [
            {"x": 12, "y": 14, "then": [{"label": label, "clicks": 1} for label in labels]},
            "109",
        ]
        await self.command("Calcule 41 plus 68.")
        self.assertEqual(self.mouse.perform.await_count, 6)
        self.assertEqual(len(self.requests), 2)
        self.assertIn("109", json.dumps(self.requests[-1][1]["input"]))

    async def test_keypad_rechecks_every_key_when_ocr_cannot_read_buttons(self):
        keys = ["AC", "4", "2", "+", "4", "2", "="]
        screen = self.finder_frames([[] for _ in keys] + [["84"]])
        self.mouse.label_target.side_effect = [
            {"application": "Calculatrice", "target_id": f"key-{i}"} for i in range(len(keys))
        ]
        self.answers = [
            {"label": keys[0], "then": [{"label": key, "clicks": 1} for key in keys[1:]]},
            "84",
        ]
        await self.command("Fais 42 plus 42 dans Calculatrice.")
        self.assertEqual(self.mouse.label_target.await_args_list, [call(key) for key in keys])
        self.assertEqual(
            self.mouse.perform.await_args_list, [call(f"key-{i}", True) for i in range(len(keys))]
        )
        self.assertEqual(screen.fresh_frame.await_count, len(keys))
        self.assertEqual(len(self.requests), 2)
        final = json.dumps(self.requests[-1][1]["input"])
        self.assertIn("84", final)
        self.assertNotIn("sequence_stopped", final)
        self.assertNotIn("key-0", final)

    async def test_named_click_stops_at_wrong_application(self):
        self.finder_frames([[], ["Documents"]])
        self.mouse.target.return_value.update(application="Other")
        self.answers = [
            {"dock_app": "Finder", "then": [{"label": "Documents", "clicks": 1}]},
            "Autre app.",
        ]
        await self.command("Ouvre Finder et Documents.")
        self.mouse.perform.assert_awaited_once_with("finder", True)
        self.assertIn("sequence_stopped", json.dumps(self.requests[-1][1]["input"]))

    async def test_invalid_continuation_sends_no_initial_click(self):
        self.answers = [
            {"dock_app": "Chrome", "then": [{"label": "Documents", "x": 12, "clicks": 1}]},
            "Erreur.",
        ]
        await self.command("Ouvre Chrome.")
        self.mouse.perform.assert_not_awaited()

    async def test_speech_between_clicks_cancels_the_continuation(self):
        self.finder_frames([[], ["Documents"], ["Images"]])
        resolving, release = asyncio.Event(), asyncio.Event()

        async def hit(*args):
            resolving.set()
            await release.wait()
            return {"application": "Finder", "target_id": "old"}

        self.mouse.target.side_effect = hit
        self.answers = [
            {"dock_app": "Finder", "then": [{"label": "Documents", "clicks": 1}]},
            "Je m’arrête.",
        ]
        first = asyncio.create_task(self.command("Ouvre Finder et Documents."))
        try:
            await asyncio.wait_for(resolving.wait(), 3)
            await self.command("Ne clique plus.")
        finally:
            release.set()
        await first
        self.mouse.perform.assert_awaited_once_with("finder", True)
        resumed = json.dumps(self.requests[-1][1]["input"])
        self.assertIn("Ne clique plus.", resumed)
        self.assertIn("mouse_click", resumed)
        self.assertIn("interrupted", resumed)

    async def test_late_action_frame_cannot_replace_new_speech(self):
        desktop = self.chat.desktop
        desktop.action_frame = 7

        async def late_frame(sequence):
            self.assertEqual(sequence, 7)
            self.host.turn += 1
            desktop.screen_size = (self.host.turn, 1512, 982)
            return (b"previous turn", 1512, 982)

        desktop.screen.fresh_frame = late_frame
        desktop.send_image = AsyncMock()
        with self.assertRaisesRegex(live_astra.Refused, "Interrupted"):
            await desktop.share_screen(self.host.turn, "after computer_click_mouse")
        desktop.send_image.assert_not_awaited()
        self.assertEqual(desktop.screen_size, (self.host.turn, 1512, 982))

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
        self.assertIsNone(self.planner.views._view)
        self.assertEqual(self.chat.status(False), "idle")

    async def test_visual_reference_drives_real_mouse_dispatch_and_expires(self):
        import io

        from PIL import Image

        jpeg = io.BytesIO()
        Image.new("RGB", (80, 60), "white").save(jpeg, "JPEG")
        self.chat.desktop.screen.frame.side_effect = None
        self.chat.desktop.screen.frame.return_value = (jpeg.getvalue(), 80, 60)
        seen = []

        async def click():
            key = f"{self.planner.views.sequence}.1"
            self.assertIn(f"[{key}] Dock", json.dumps(self.requests[-1][1]["input"]))
            seen.append(key)
            return {"target": key}

        self.answers = [click, "Chrome ouvert."]
        await self.command("Ouvre Chrome.")
        self.mouse.perform.assert_awaited_once_with("chrome", True)
        self.assertNotIn(f"[{seen[0]}] Dock", json.dumps(self.requests[-1][1]["input"]))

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

    async def test_label_miss_refreshes_the_view_without_a_false_failure_caption(self):
        self.mouse.label_target.side_effect = live_desktop.UnsupportedResourceError(
            "No visible control matches that label."
        )
        self.mouse.target = AsyncMock(return_value={"application": "Finder", "target_id": "icon"})
        self.mouse.double_click = AsyncMock(return_value={"sent": "mouse_double_click"})
        self.answers = [
            {"tool": "computer_double_click_mouse", "label": "RBC"},
            {"tool": "computer_double_click_mouse", "x": 850, "y": 238},
            "RBC ouvert.",
        ]
        with patch.object(self.chat, "caption", wraps=self.chat.caption) as caption:
            await self.command("Ouvre RBC.")
        self.assertEqual(len(self.requests), 3)
        retry = json.dumps(self.requests[1][1]["input"])
        self.assertIn("No click sent", retry)
        self.assertIn("input_image", retry)
        self.assertNotIn("non vérifié", str(caption.call_args_list))
        self.mouse.target.assert_awaited_once_with(850, 238, 1512, 982)
        self.mouse.double_click.assert_awaited_once_with("icon")
        self.assertEqual(self.host.cursor.caption, ("RBC ouvert.", True))

    async def test_empty_or_stop_stays_local(self):
        await self.command("")
        self.assertFalse(self.chat.final.is_set())
        self.assertEqual(self.chat.status(False), "idle")
        await self.command("Stop.")
        self.assertTrue(self.chat.stopped.is_set())
        self.assertFalse(self.requests)

    async def test_steer_a_running_finder_task_without_losing_the_first_steps(self):
        planning = asyncio.Event()
        ready = asyncio.Event()

        async def pending():
            planning.set()
            await ready.wait()
            return {"label": "stale"}

        self.mouse.dock_items.return_value["items"][0].update(
            application="Finder", target_id="finder"
        )
        self.mouse.label_target.return_value.update(application="Finder")
        self.mouse.double_click = AsyncMock(return_value={"sent": "mouse_double_click"})
        self.answers = [
            {"dock_app": "Finder"},
            pending,
            {"label": "Documents"},
            {"tool": "computer_double_click_mouse", "label": "RBC"},
            "RBC ouvert.",
        ]
        first = asyncio.create_task(self.command("Ouvre Finder et va dans Documents."))
        await asyncio.wait_for(planning.wait(), 5)
        try:
            await self.command("Puis va dans RBC.")
            self.assertEqual(self.chat.status(False), "thinking")
        finally:
            ready.set()
        await first
        self.assertEqual(len(self.requests), 5)
        resumed = json.dumps(self.requests[2][1]["input"])
        self.assertIn("Ouvre Finder et va dans Documents.", resumed)
        self.assertIn("Puis va dans RBC.", resumed)
        self.assertIn("mouse_click", resumed)
        self.assertIn("input_image", resumed)
        self.assertEqual(
            self.mouse.perform.await_args_list, [call("finder", True), call("link", True)]
        )
        self.assertEqual(self.mouse.label_target.await_args_list, [call("Documents"), call("RBC")])
        self.mouse.double_click.assert_awaited_once()
        self.assertEqual(self.host.cursor.caption, ("RBC ouvert.", True))
        self.assertEqual(self.chat.status(False), "idle")

    async def test_empty_speech_preserves_the_start_of_the_caption(self):
        started, resume = asyncio.Event(), asyncio.Event()

        async def pending():
            self.chat.hear(None, "L’icône ", "assistant", False)
            started.set()
            await resume.wait()
            return "est dans le Dock."

        self.answers = [pending]
        first = asyncio.create_task(self.command("Où est l’icône ?"))
        await asyncio.wait_for(started.wait(), 2)
        try:
            await self.command("")
        finally:
            resume.set()
        await first
        self.assertEqual(self.host.cursor.caption, ("L’icône est dans le Dock.", True))

    async def test_key_receipts_do_not_keep_repeating_the_tree_with_a_new_frame(self):
        desktop = self.chat.desktop
        desktop.proposal = AsyncMock(
            return_value={"application": "Finder", "action": {"type": "press_key"}}
        )
        desktop.execute = AsyncMock(
            return_value={
                "sent": "press_key",
                "tree": "large tree text",
                "keys_sent": 4,
                "application": "Finder",
                "foreground": True,
                "title": "Documents",
            }
        )
        self.answers = [
            {"tool": "computer_press_key", "key": "down", "modifiers": ["shift"], "repeat": 4},
            "OK.",
        ]
        await self.command("Étends la sélection.")
        sent = json.dumps(self.requests[-1][1]["input"])
        self.assertNotIn("large tree text", sent)
        self.assertIn("keys_sent", sent)
        self.assertIn("Documents", sent)
        self.assertIn("input_image", sent)

    async def test_empty_speech_during_planning_keeps_the_checked_dock_reference(self):
        self.finder_frames([[], ["Documents"]])
        planning, release = asyncio.Event(), asyncio.Event()

        async def pending():
            key = f"{self.planner.views.sequence}.1"
            await release.wait()
            return {"target": key}

        same_request = self.planner.same_request

        def compare(preview, final):
            matched = same_request(preview, final)
            if matched:
                planning.set()
            return matched

        self.enterContext(patch.object(self.planner, "same_request", side_effect=compare))
        self.answers = [pending, "Finder ouvert."]
        await self.start_preview("Ouvre Finder.")
        first = asyncio.create_task(self.finish_preview("Ouvre Finder."))
        await asyncio.wait_for(planning.wait(), 2)
        try:
            sequence = self.planner.views.sequence
            await self.command("")
            self.assertEqual(self.planner.views.sequence, sequence)
        finally:
            release.set()
        await first
        self.mouse.perform.assert_awaited_once_with("finder", True)
        self.assertEqual(len(self.requests), 2)
        self.assertIn("Documents", json.dumps(self.requests[-1][1]["input"]))
        self.assertIsNone(self.turns.held_frame)

    async def test_empty_speech_never_restores_a_changed_dock_target(self):
        self.finder_frames([[], ["Changed"]])
        planning, release = asyncio.Event(), asyncio.Event()

        async def pending():
            key = f"{self.planner.views.sequence}.1"
            planning.set()
            await release.wait()
            return {"target": key}

        self.answers = [pending, "Oups."]
        first = asyncio.create_task(self.command("Ouvre Finder."))
        await asyncio.wait_for(planning.wait(), 2)
        try:
            self.mouse.dock_items.return_value["items"][0]["target_id"] = "different"
            await self.command("")
        finally:
            release.set()
        await first
        self.mouse.perform.assert_not_awaited()
        self.assertIn("No click sent", json.dumps(self.requests[-1][1]["input"]))

    async def test_empty_speech_preserves_the_running_task(self):
        planning = asyncio.Event()
        ready = asyncio.Event()

        async def pending():
            planning.set()
            await ready.wait()
            return {"label": "Documents"}

        self.answers = [{"dock_app": "Chrome"}, pending, "Documents ouvert."]
        first = asyncio.create_task(self.command("Ouvre le navigateur et clique sur Documents."))
        await asyncio.wait_for(planning.wait(), 5)
        await self.command("")
        ready.set()
        await first
        self.assertEqual(len(self.requests), 3)
        self.mouse.label_target.assert_awaited_once_with("Documents")
        self.assertEqual(self.mouse.perform.await_count, 2)
        self.assertEqual(self.host.cursor.caption, ("Documents ouvert.", True))

    async def test_correction_overrides_unfinished_action(self):
        planning = asyncio.Event()
        ready = asyncio.Event()

        async def pending():
            planning.set()
            await ready.wait()
            return {"label": "Documents"}

        self.answers = [pending, {"label": "Images"}, "Images ouvert."]
        first = asyncio.create_task(self.command("Clique sur Documents."))
        await asyncio.wait_for(planning.wait(), 5)
        await self.command("Non, clique sur Images.")
        ready.set()
        await first
        self.mouse.label_target.assert_awaited_once_with("Images")
        corrected = json.dumps(self.requests[1][1]["input"])
        self.assertIn("Non, clique sur Images.", corrected)
        self.assertIn("data:image/jpeg;base64,AQ==", corrected)
        self.assertNotIn("data:image/jpeg;base64,AA==", corrected)
        self.assertIsNone(self.turns.held_frame)
        self.assertEqual(self.host.cursor.caption, ("Images ouvert.", True))

    async def test_speech_during_local_stt_preserves_both_phrases(self):
        decoding = asyncio.Event()
        ready = asyncio.Event()

        async def transcribe(frame):
            if not decoding.is_set():
                decoding.set()
                await ready.wait()
                return SimpleNamespace(text="Ouvre Finder.")
            return SimpleNamespace(text="Puis va dans Documents.")

        self.stt.transcribe.side_effect = transcribe
        self.answers = ["Documents ouvert."]
        first = asyncio.create_task(self.command("first"))
        await asyncio.wait_for(decoding.wait(), 2)
        self.speech(VADEventType.SPEECH_START)
        ready.set()
        await first
        self.assertFalse(self.requests)
        self.speech(VADEventType.SPEECH_END)
        await asyncio.gather(*self.turns.tasks)
        self.assertEqual(len(self.requests), 1)
        self.assertIn("Ouvre Finder. Puis va dans Documents.", json.dumps(self.requests[0][1]))

    async def test_correction_during_pointer_motion_precedes_the_next_model_request(self):
        moving, interrupted, stopped = asyncio.Event(), asyncio.Event(), asyncio.Event()

        async def gesture(*args):
            moving.set()
            await interrupted.wait()
            stopped.set()
            raise asyncio.CancelledError

        self.mouse.stop.side_effect = interrupted.set
        self.mouse.perform.side_effect = gesture
        self.answers = [{"dock_app": "Chrome"}, "Je vois le Dock."]
        first = asyncio.create_task(self.command("Ouvre Chrome."))
        await asyncio.wait_for(moving.wait(), 5)
        self.speech(VADEventType.SPEECH_START)
        await asyncio.wait_for(stopped.wait(), 2)
        await asyncio.sleep(0.05)
        self.assertEqual(len(self.requests), 1)
        self.stt.transcribe.return_value = SimpleNamespace(text="Non, décris le Dock.")
        self.speech(VADEventType.SPEECH_END)
        await first
        self.assertEqual(len(self.requests), 2)
        latest = json.dumps(self.requests[-1][1]["input"], ensure_ascii=False)
        self.assertIn("Non, décris le Dock.", latest)
        self.assertIn("input_image", latest)
        self.assertEqual(self.host.cursor.caption, ("Je vois le Dock.", True))

    async def test_unreadable_followup_cannot_resume_a_pending_gesture(self):
        planning = asyncio.Event()

        async def pending():
            planning.set()
            await asyncio.Event().wait()

        self.answers = [pending]
        first = asyncio.create_task(self.command("Ouvre Chrome."))
        await asyncio.wait_for(planning.wait(), 5)
        self.stt.transcribe.side_effect = RuntimeError("private speech")
        await self.command("Stop.")
        with self.assertRaises(asyncio.CancelledError):
            await first
        self.mouse.perform.assert_not_awaited()
        self.assertEqual(self.host.cursor.caption, ("Cohere indisponible.", True))
        self.assertFalse(self.chat.final.is_set())

    async def test_spoken_stop_cancels_a_model_request_while_it_is_waiting(self):
        planning = asyncio.Event()

        async def pending():
            planning.set()
            await asyncio.Event().wait()

        self.answers = [pending]
        first = asyncio.create_task(self.command("Ouvre le navigateur."))
        await asyncio.wait_for(planning.wait(), 5)
        await self.command("Stop.")
        with self.assertRaises(asyncio.CancelledError):
            await first
        self.mouse.perform.assert_not_awaited()
        self.assertTrue(self.chat.stopped.is_set())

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
