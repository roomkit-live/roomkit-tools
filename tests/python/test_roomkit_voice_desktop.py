"""Exercise the actual voice tool handler without reading a personal desktop."""

import asyncio
import json
import sys
import unittest
from pathlib import Path
from unittest.mock import AsyncMock, Mock, patch

from roomkit import RoomKit
from roomkit.voice.realtime import MockRealtimeProvider, MockRealtimeTransport

EXAMPLES = Path(__file__).resolve().parents[2] / "examples"
with patch.object(sys, "path", [str(EXAMPLES), *sys.path]):
    import live_desktop
    import roomkit_realtime_browser as demo
    from native_cursor import NativeCursor

TREE = """Window frame in desktop units: x=24, y=30, width=400, height=300.
- [1] AXWindow "Form"
  - [2] AXTextField "Message"
  - [3] AXButton "Send"
"""
WINDOW = {"application": "Form", "title": "Fixture", "window_id": "win-1"}


def observation(text=TREE):
    return {"text": text, "data": {"screenshot": None}}


def driver():
    return Mock(
        list_windows=AsyncMock(return_value={"data": {"windows": [WINDOW], "truncated": False}}),
        inspect_window=AsyncMock(return_value=observation()),
        act=AsyncMock(),
        cursor_events=Mock(return_value=[]),
    )


class VoiceDesktopTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.host = demo.Browser(cursor=False)
        self.desktop = demo.Desktop(self.host)
        self.chat = demo.Conversation(
            self.host, live=True, desktop=self.desktop, log_transcript=False
        )
        self.driver = driver()
        self.factory = self.enterContext(
            patch.object(live_desktop, "NativeDriver", return_value=self.driver)
        )
        self.addCleanup(self.chat.stop)
        self.say("Utilise le formulaire.")

    def say(self, text):
        self.chat.speech_start(None)
        self.chat.hear(None, text, "user", True)

    async def call(self, name, **args):
        return json.loads(await self.chat.handle(name, args))

    async def select(self):
        result = await self.call("computer_list_windows", application="Form")
        self.assertEqual(result["windows"], [WINDOW])
        return (await self.call("computer_inspect_window", window_id="win-1"))["version"]

    async def test_desktop_must_be_explicit(self):
        self.assertNotIn(
            "computer_type_text", {t["name"] for t in demo.Conversation(self.host, live=True).tools}
        )
        self.assertNotIn("computer_drag", {t["name"] for t in self.chat.tools})
        self.assertIn("computer_drag", {t["name"] for t in live_desktop.desktop_tools(True)})
        with self.assertRaises(ValueError):
            demo.Conversation(self.host, desktop=self.desktop)

    async def test_open_uses_exact_installed_application(self):
        with (
            patch.object(self.desktop, "apps", return_value=["Form", "Forms"]),
            patch.object(live_desktop, "AppOpenTool") as opener,
        ):
            opener.return_value.call = AsyncMock()
            self.assertIn("error", await self.call("app_open", application="for"))
            self.assertIn(
                "error", await self.call("app_open", application="https://something.test")
            )
            result = await self.call("app_open", application="form")
            opener.return_value.call.assert_awaited_once_with({"application": "Form"})
            self.assertEqual(result["windows"], [WINDOW])

    async def test_bind_read_click_type_and_key(self):
        self.assertIn("error", await self.call("computer_inspect_window", window_id="unknown"))
        version = await self.select()
        self.driver.enable_control.assert_called_once_with("win-1")
        result = await self.call("computer_click_element", version=version, row=2)
        self.driver.act.assert_awaited_once_with(
            {
                "window_id": "win-1",
                "delivery_mode": "foreground",
                "action": {"type": "click_element", "name": "Message", "row": 2},
            }
        )
        self.assertIn("error", await self.call("computer_type_text", version=version, text="stale"))
        result = await self.call("computer_type_text", version=result["version"], text="Bonjour !")
        self.assertEqual(self.driver.act.await_args.args[0]["action"]["text"], "Bonjour !")
        result = await self.call(
            "computer_press_key", version=result["version"], key="a", modifiers=["cmd"]
        )
        self.assertEqual(result["sent"], "press_key")
        self.assertFalse(result["verified"])
        self.assertEqual(self.driver.act.await_count, 3)

    async def test_stale_window_and_unknown_rows_never_receive_input(self):
        version = await self.select()
        self.assertIn("error", await self.call("computer_click_element", version=version, row=99))
        self.driver.inspect_window.return_value = observation(
            TREE.replace("Message", "Other field")
        )
        result = await self.call("computer_click_element", version=version, row=2)
        self.assertIn("changed", result["error"])
        self.driver.act.assert_not_awaited()

    async def test_confirmation_pins_exact_action_and_window(self):
        version = await self.select()
        args = {"row": 3, "version": version}
        result = await self.call("computer_click_element", **args)
        self.assertTrue(result["confirmation_required"])
        self.assertEqual(self.chat.status(False), "confirm")
        self.say("Oui")
        self.assertIn("error", await self.call("computer_click_element", row=2, version=version))
        self.driver.act.assert_not_awaited()
        self.say("Je veux envoyer.")
        await self.call("computer_click_element", **args)
        self.say("Oui.")
        result = await self.call("computer_click_element", **args)
        self.assertEqual(result["sent"], "click_element")
        self.driver.act.assert_awaited_once()

    async def test_switching_windows_retires_driver_and_stop_cancels_input(self):
        self.host.cursor = NativeCursor(visible=False)
        await self.select()
        self.assertIn(self.driver, self.host.cursor.sources)
        other = driver()
        other.list_windows.return_value = {
            "data": {"windows": [WINDOW | {"window_id": "two"}], "truncated": False}
        }
        self.factory.return_value = other
        await self.call("computer_list_windows")
        await self.call("computer_inspect_window", window_id="two")
        self.driver.stop.assert_called_once()
        self.assertEqual(self.host.cursor.sources, {other})
        self.chat.stop()
        other.stop.assert_called_once()
        self.assertFalse(self.host.cursor.sources)

    async def test_cursor_status_follows_real_provider_callbacks(self):
        async with RoomKit() as kit:
            provider = MockRealtimeProvider()
            channel = demo.attach(kit, provider, MockRealtimeTransport(), self.chat, "alloy")
            await kit.create_room(room_id="live")
            await kit.attach_channel("live", "voice")
            session = await channel.start_session("live", "local", connection=None)
            self.assertIn("computer_list_windows", provider.calls[0].args["system_prompt"])
            self.assertEqual(self.chat.status(False), "idle")
            await provider.simulate_speech_start(session)
            self.assertEqual(self.chat.status(False), "hearing")
            await provider.simulate_speech_end(session)
            self.assertEqual(self.chat.status(False), "thinking")
            await provider.simulate_response_start(session)
            self.assertEqual(self.chat.status(True), "speaking")
            await provider.simulate_response_end(session)
            self.assertEqual(self.chat.status(True), "speaking")
            self.assertEqual(self.chat.status(False), "idle")
            await channel.end_session(session)

    async def test_cursor_exists_before_a_window_and_survives_target_release(self):
        states = asyncio.Queue()
        cursor = NativeCursor(visible=False)
        cursor._draw = AsyncMock(side_effect=states.put_nowait)
        async with cursor, asyncio.timeout(2):
            self.assertEqual((await states.get())["action"], "connecting")
            cursor.follow(self.driver)
            self.driver.cursor_events.side_effect = [[{"phase": "target", "point": [10, 20]}], []]
            self.assertEqual((await states.get())["point"], [10, 20])
            cursor.forget(self.driver)
            cursor.state = "speaking"
            self.assertEqual((await states.get())["action"], "speaking")
