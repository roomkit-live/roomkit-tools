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
    import live_browser
    import live_desktop
    import roomkit_realtime_browser as demo
    from native_cursor import NativeCursor

TREE = """Window frame in desktop units: x=24, y=30, width=400, height=300.
- [1] AXWindow "Form"
  - [2] AXTextField "Message"
  - [3] AXButton "Send"
"""
CHROME = {"application": "Google Chrome", "title": "Old tab", "window_id": "chrome-1"}
PAGE = """- [1] AXWindow "RoomKit - Google Chrome"
  - [2] AXWebArea origin=https://roomkit.live "Home"
    - [3] AXHeading "Conversations"
    - [4] AXLink origin=https://roomkit.live "Documentation"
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

    def show(self, *windows):
        self.driver.list_windows.return_value["data"]["windows"] = list(windows)
        self.driver.inspect_window.return_value = observation(PAGE)

        def bring_forward(request):
            if request["action"]["type"] == "focus_window":
                current = self.driver.list_windows.return_value["data"]["windows"]
                current.sort(key=lambda w: w["window_id"] != request["window_id"])

        self.driver.act.side_effect = bring_forward
        opener = self.enterContext(patch.object(live_desktop, "AppOpenTool"))
        opener.return_value.call = AsyncMock()
        return opener.return_value.call

    async def test_existing_browser_refreshes_same_window_on_followup(self):
        opener = self.show(WINDOW, CHROME)
        self.host.driver = driver()  # An older temporary browser must stay out of the answer.
        self.say("Ouvre mon navigateur web existant.")
        result = await self.call("browser_existing")
        opener.assert_not_awaited()
        self.driver.act.assert_awaited_once_with(
            {"window_id": "chrome-1", "action": {"type": "focus_window"}}
        )
        self.driver.act.reset_mock()
        self.assertEqual(result["window_id"], "chrome-1")
        self.assertEqual(result["origin"], "https://roomkit.live")
        self.assertEqual(result["title"], "RoomKit - Google Chrome")
        self.assertEqual(result["excerpt"], "Conversations")
        self.driver.enable_control.assert_called_once_with("chrome-1")
        self.assertFalse(self.chat.active())
        self.driver.inspect_window.return_value = observation(
            PAGE.replace("RoomKit", "New tab").replace("Conversations", "Today's news")
        )
        self.say("Et maintenant, dis-moi ce que tu vois.")
        refreshed = await self.call("browser_read")
        self.assertEqual(refreshed["title"], "New tab - Google Chrome")
        self.assertEqual(refreshed["excerpt"], "Today's news")
        self.assertNotEqual(refreshed["version"], result["version"])
        self.assertEqual(refreshed["window_id"], result["window_id"])
        self.assertIn("error", await self.call("browser_follow", version=result["version"], row=4))
        self.host.driver.inspect_window.assert_not_awaited()
        self.driver.act.assert_not_awaited()
        self.say("Clique sur Documentation.")
        click = await self.call("computer_click_element", version=refreshed["version"], row=4)
        self.assertEqual(click["sent"], "click_element")
        self.assertEqual(self.driver.act.await_args.args[0]["window_id"], "chrome-1")

    async def test_existing_browser_never_opens_a_new_profile_or_guesses(self):
        opener = self.show(WINDOW)
        self.assertIn("visible", (await self.call("browser_existing"))["error"])
        self.assertIn("error", await self.call("browser_existing", host="roomkit.live"))
        self.driver.list_windows.return_value["data"]["windows"] = [
            WINDOW,
            CHROME,
            CHROME | {"window_id": "chrome-2"},
        ]
        result = await self.call("browser_existing", browser="Chrome")
        self.assertTrue(result["selection_required"])
        self.assertEqual([w["window_id"] for w in result["windows"]], ["chrome-1", "chrome-2"])
        opener.assert_not_awaited()
        self.driver.inspect_window.assert_not_awaited()
        self.say("La deuxième.")
        chosen = await self.call("computer_inspect_window", window_id="chrome-2")
        self.assertEqual(chosen["window_id"], "chrome-2")
        self.assertEqual((await self.call("browser_read"))["window_id"], "chrome-2")

    async def test_browser_read_alone_inspects_without_launching_or_changing_focus(self):
        opener = self.show(WINDOW, CHROME)
        self.say("Qu'est-ce que tu vois dans mon navigateur ?")
        self.assertEqual((await self.call("browser_read"))["excerpt"], "Conversations")
        opener.assert_not_awaited()
        self.driver.act.assert_not_awaited()

    async def test_named_launch_in_desktop_mode_returns_observation(self):
        self.show(WINDOW, CHROME)
        with (
            patch.object(live_browser, "installed_browsers", return_value=["Google Chrome"]),
            patch.object(live_browser, "AppOpenTool") as opener,
        ):
            opener.return_value.call = AsyncMock()
            result = await self.call("browser_launch", browser="Chrome", host="roomkit.live")
            opener.return_value.call.assert_awaited_once_with(
                {"application": "Google Chrome", "url": "https://roomkit.live/"}
            )
        self.assertNotIn("message", result)
        self.assertEqual(result["excerpt"], "Conversations")
        self.assertEqual(result["window_id"], (await self.call("browser_read"))["window_id"])

    async def test_browser_activation_honors_interruption(self):
        self.show(WINDOW, CHROME)
        self.driver.act.side_effect = lambda args: self.say("Attends.")
        result = await self.call("browser_existing")
        self.assertIn("Interrupted", result["error"])
        self.driver.inspect_window.assert_awaited_once()
        self.assertFalse(self.driver.inspect_window.await_args.args[0]["include_screenshot"])

    async def test_foreground_browser_needs_no_activation(self):
        opener = self.show(CHROME, CHROME | {"window_id": "chrome-2"})
        result = await self.call("browser_existing")
        self.assertEqual(result["window_id"], "chrome-1")
        opener.assert_not_awaited()

    async def test_closed_window_never_relaunches_the_app(self):
        opener = self.show(WINDOW, CHROME)
        self.driver.list_windows.side_effect = [
            {"data": {"windows": [WINDOW, CHROME], "truncated": False}},
            {"data": {"windows": [WINDOW], "truncated": False}},
        ]
        self.assertIn("disappeared", (await self.call("browser_existing"))["error"])
        opener.assert_not_awaited()
        self.driver.inspect_window.assert_not_awaited()

    async def test_visual_link_click_requires_fresh_image_and_spoken_confirmation(self):
        self.show(CHROME)
        chat = demo.Conversation(self.host, live=True, desktop=demo.Desktop(self.host, vision=True))
        self.chat = chat
        self.addCleanup(chat.stop)
        chat.desktop.send_image = AsyncMock()
        self.driver.inspect_window.return_value = {
            "text": "Window pixels: 800 x 500, origin at the top left.\n" + PAGE,
            "data": {"screenshot": {"base64": "fixture"}},
        }
        with patch.object(live_desktop, "thumbnail", return_value=b"jpeg"):
            self.say("Lis mon navigateur.")
            report = await self.call("browser_read")
            self.assertEqual(report["original_pixels"], "800 x 500")
            chat.desktop.send_image.assert_awaited_once()
            self.say("Clique sur le lien visible.")
            args = {"version": report["version"], "x": 36, "y": 90}
            self.assertTrue((await self.call("computer_click", **args))["confirmation_required"])
            self.driver.act.assert_not_awaited()
            self.say("Oui.")
            self.assertEqual((await self.call("computer_click", **args))["sent"], "click")
            self.driver.act.assert_awaited_once()
            self.assertEqual(self.driver.act.await_args.args[0]["window_id"], "chrome-1")

    async def test_missing_capture_preserves_text_and_disables_pixel_actions(self):
        self.show(CHROME)
        self.desktop.vision = True
        self.desktop.send_image = AsyncMock()
        self.driver.inspect_window.side_effect = [
            observation(PAGE),
            live_desktop.AccessRefusedError("screen recording"),
            observation(PAGE),
        ]
        result = await self.call("browser_existing")
        self.assertEqual(result["excerpt"], "Conversations")
        self.assertIn("unavailable", result["capture"])
        self.desktop.send_image.assert_not_awaited()
        with self.assertRaisesRegex(demo.Refused, "No current image"):
            await self.desktop.proposal("computer_click", {"version": result["version"]})

    async def test_browser_only_session_has_no_personal_window_access(self):
        opener = self.show(CHROME)
        chat = demo.Conversation(self.host, live=True)
        self.assertNotIn("browser_existing", {t["name"] for t in chat.tools})
        chat.hear(None, "Ouvre mon navigateur.", "user", True)
        self.assertIn("error", json.loads(await chat.handle("browser_existing", {})))
        self.assertIn("error", json.loads(await chat.handle("browser_read", {})))
        self.factory.assert_not_called()
        opener.assert_not_awaited()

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
            listing = self.driver.list_windows.return_value["data"]
            listing["windows"] = []
            opener.return_value.call.side_effect = lambda args: listing["windows"].append(WINDOW)
            self.say("Ouvre Form")
            result = await self.call("app_open", application="form")
            opener.return_value.call.assert_awaited_once_with({"application": "Form"})
            self.assertEqual(result["tree"], TREE)
            self.assertTrue(result["foreground"])

    async def test_app_name_in_runtime_title_beats_similarly_named_installed_app(self):
        main = {"application": "python", "title": "roomkit assistant", "window_id": "main"}
        settings = main | {"title": "Settings — roomkit assistant", "window_id": "prefs"}
        opener = self.show(WINDOW, settings, main)
        self.driver.inspect_window.return_value = observation(TREE)
        self.say("Tu pourrais ouvrir RoomKit Assistant ?")
        with patch.object(self.desktop, "apps", return_value=["RoomKit Devices"]):
            listed = await self.call("app_list", query="RoomKit Assistant")
            self.assertEqual(listed["windows"], [settings, main])
            result = await self.call("app_open", application="RoomKit Assistant")
        opener.assert_not_awaited()
        self.driver.act.assert_awaited_once_with(
            {"window_id": "main", "action": {"type": "focus_window"}}
        )
        self.assertTrue(result["foreground"])
        self.assertEqual(result["tree"], TREE)
        self.assertEqual(result["window_id"], "main")
        self.assertEqual(self.driver.inspect_window.await_count, 2)

    async def test_wrong_app_cannot_be_substituted_when_the_model_guesses(self):
        opener = self.show(WINDOW, CHROME | {"title": "RoomKit Assistant"})
        self.say("Ouvre RoomKit Assistant.")
        with patch.object(self.desktop, "apps", return_value=["RoomKit Devices"]):
            self.assertIn("error", await self.call("app_open", application="RoomKit Assistant"))
            result = await self.call("app_open", application="RoomKit Devices")
            self.assertTrue(result["confirmation_required"])
        self.driver.inspect_window.assert_not_awaited()
        opener.assert_not_awaited()

    async def test_current_window_refresh_and_failed_focus_do_not_claim_success(self):
        self.show(WINDOW, CHROME)
        self.driver.act.side_effect = None
        self.say("Montre-moi le navigateur.")
        result = await self.call("browser_existing")
        self.assertIn("not in front", result["error"])
        self.say("Regarde la fenêtre devant moi.")
        self.driver.inspect_window.return_value = observation(TREE)
        observed = await self.call("computer_current_window")
        self.assertTrue(observed["foreground"])
        self.assertEqual(observed["window_id"], WINDOW["window_id"])
        self.assertEqual(observed["tree"], TREE)

    async def test_duplicate_titles_need_a_choice_before_focus(self):
        w = WINDOW | {"application": "python", "title": "Example App"}
        opener = self.show(CHROME, w, w | {"window_id": "second"})
        self.say("Ouvre Example App.")
        result = await self.call("app_open", application="Example App")
        self.assertTrue(result["selection_required"])
        self.driver.act.assert_not_awaited()
        self.say("La deuxième.")
        chosen = await self.call("computer_focus_window", window_id="second")
        self.assertTrue(chosen["foreground"])
        self.assertEqual(chosen["window_id"], "second")
        opener.assert_not_awaited()

    async def test_resize_cannot_stand_in_for_bringing_a_window_forward(self):
        version = await self.select()
        self.say("Je ne la vois pas.")
        result = await self.call(
            "computer_set_window_frame", version=version, x=10, y=10, width=700, height=400
        )
        self.assertTrue(result["confirmation_required"])
        self.driver.act.assert_not_awaited()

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
        self.assertNotEqual(version, result["version"])
        self.assertIn("Other field", result["tree"])
        self.assertEqual(self.desktop.version, result["version"])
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
            config = provider.calls[0].args
            self.assertIn("sans parler", config["system_prompt"])
            self.assertIn("computer_list_windows", config["system_prompt"])
            names = [t["name"] for t in config["tools"]]
            self.assertEqual(names.count("computer_focus_window"), 1)
            self.assertIn("computer_current_window", names)
            self.assertIn("browser_existing", config["system_prompt"])
            self.assertIn("browser_existing", {t["name"] for t in config["tools"]})
            self.assertNotIn("No inspection of personal windows", str(config["tools"]))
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
