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

    def use_screen(self):
        self.desktop = demo.Desktop(self.host, full_screen=True)
        self.desktop.send_image = AsyncMock()
        self.chat = demo.Conversation(
            self.host, live=True, desktop=self.desktop, log_transcript=False
        )
        self.addCleanup(self.chat.stop)
        self.enterContext(patch.object(live_desktop, "thumbnail", return_value=b"screen JPEG"))
        capture = self.enterContext(patch.object(live_desktop, "ScreenCaptureTool"))
        capture.return_value.call = AsyncMock(
            return_value={
                "data": {
                    "target": "screen",
                    "image": {"base64": "test PNG"},
                    "width": 1500,
                    "height": 950,
                }
            }
        )
        return capture.return_value.call

    def use_mouse(self):
        self.use_screen()
        mouse = Mock(
            dock_items=AsyncMock(
                return_value={
                    "axis": "horizontal",
                    "items": [
                        None,
                        {"application": "Spotify", "target_id": "music"},
                        {"application": "Python", "target_id": "neighbour"},
                    ],
                }
            ),
            perform=AsyncMock(return_value={"sent": "mouse_click", "verified": False}),
            target=AsyncMock(return_value={"application": "Form", "target_id": "button"}),
        )
        self.desktop.mouse = mouse
        return mouse

    async def test_real_dock_click_uses_relative_position_without_opening_an_app(self):
        mouse = self.use_mouse()
        args = {"dock_app": "Spotify", "side": "right"}
        self.say("Clique sur l’icône à droite de Spotify.")
        dock = await self.call("computer_dock")
        self.assertEqual(dock["items"], [None, "Spotify", "Python"])
        with patch.object(live_desktop, "AppOpenTool") as opener:
            self.assertIn("error", await self.call("app_open", application="Python"))
            result = await self.call("computer_click_mouse", **args)
            mouse.perform.assert_awaited_once_with("neighbour", True)
            self.assertEqual(result["sent"], "mouse_click")
            self.assertFalse(result["verified"])
            self.assertEqual(result["screen"]["display"], "main")
            self.factory.assert_not_called()
            opener.assert_not_called()

    async def test_no_skipping_dock_gaps_or_reusing_an_approval_after_reordering(self):
        mouse = self.use_mouse()
        args = {"dock_app": "Spotify"}
        self.say("Montre le Dock.")
        for side in ["left", "above", "below"]:
            self.assertIn("error", await self.call("computer_move_mouse", side=side, **args))
        self.assertIn("error", await self.call("computer_move_mouse", x=1, y=2, **args))
        args["side"] = "right"
        self.assertTrue((await self.call("computer_click_mouse", **args))["confirmation_required"])
        mouse.dock_items.return_value["items"][2]["target_id"] = "different"
        self.say("Oui.")
        self.assertIn("error", await self.call("computer_click_mouse", **args))
        mouse.perform.assert_not_called()

    async def test_screen_mouse_uses_actual_image_size_and_move_never_clicks(self):
        mouse = self.use_mouse()
        mouse.perform.return_value = {"sent": "mouse_move"}
        self.say("Montre-moi ce bouton.")
        self.assertIn("error", await self.call("computer_move_mouse", x=1500, y=10))
        self.assertIn("error", await self.call("computer_move_mouse", x=1))
        self.assertIn("error", await self.call("computer_move_mouse", x=-5, y=0))
        result = await self.call("computer_move_mouse", x=860, y=76)
        self.assertEqual(result["sent"], "mouse_move")
        mouse.target.assert_awaited_once_with(860, 76, 1500, 950)
        mouse.perform.assert_awaited_once_with("button", False)
        self.desktop.send_image.side_effect = RuntimeError("no connection")
        self.say("Regarde encore.")
        self.assertIn("error", await self.call("computer_move_mouse", x=860, y=76))
        self.assertEqual(mouse.perform.await_count, 1)

    async def test_new_speech_interrupts_physical_motion(self):
        mouse = self.use_mouse()
        entered = asyncio.Event()
        released = asyncio.Event()

        async def move(*args):
            entered.set()
            await released.wait()
            raise asyncio.CancelledError

        mouse.perform.side_effect = move
        mouse.stop.side_effect = released.set
        self.say("Montre Spotify.")
        task = asyncio.create_task(self.call("computer_move_mouse", dock_app="Spotify"))
        await asyncio.wait_for(entered.wait(), 1)
        self.chat.speech_start(None)
        self.assertIn("Interrupted", (await asyncio.wait_for(task, 1))["error"])
        mouse.stop.assert_called_once()
        await self.chat.screen_task

    async def test_cursor_pipe_error_cannot_mask_cancellation_or_normal_voice_stop(self):
        for error in (ConnectionResetError, BrokenPipeError):
            cursor = NativeCursor(visible=False)

            async def broken(failure=error):
                raise failure("closed")

            cursor._task = asyncio.create_task(broken())
            await asyncio.sleep(0)
            with self.assertRaises(error):
                cursor.check()
            await cursor.__aexit__(asyncio.CancelledError, asyncio.CancelledError(), None)
            cursor.state = "stopped"
            await cursor.__aexit__(None, None, None)

    async def test_window_vision_does_not_share_the_desktop(self):
        with patch.object(live_desktop, "ScreenCaptureTool") as capture:
            chat = demo.Conversation(
                self.host, live=True, desktop=demo.Desktop(self.host, vision=True)
            )
            chat.desktop.send_image = AsyncMock()
            self.addCleanup(chat.stop)
            chat.speech_start(None)
            chat.hear(None, "Regarde le Dock.", "user", True)
            self.assertIn("error", json.loads(await chat.handle("computer_screen", {})))
            self.assertIsNone(chat.screen_task)
            self.assertIsNone(chat.desktop.mouse)
            self.assertFalse(live_desktop.MOUSE.intersection(t["name"] for t in chat.tools))
            capture.assert_not_called()

    async def test_screen_arrives_during_speech_and_refresh_is_independent_of_window_access(self):
        capture = self.use_screen()
        async with RoomKit() as kit:
            provider = MockRealtimeProvider()
            channel = demo.attach(kit, provider, MockRealtimeTransport(), self.chat, "alloy")
            await kit.create_room(room_id="live")
            await kit.attach_channel("live", "voice")
            session = await channel.start_session("live", "local", connection=None)
            config = provider.calls[0].args
            self.assertIn("computer_screen", {tool["name"] for tool in config["tools"]})
            self.assertIn("computer_screen", config["system_prompt"])
            self.assertNotIn("app_open", config["system_prompt"])
            self.assertNotIn("app_open", {tool["name"] for tool in config["tools"]})
            capture.assert_not_awaited()
            await provider.simulate_speech_start(session)
            await self.chat.screen_task
            capture.assert_awaited_once_with({"target": "screen"})
            self.assertFalse(self.chat.final.is_set())
            self.desktop.send_image.assert_awaited_once()
            await provider.simulate_transcription(session, "Regarde à côté de Spotify.", "user")
            result = await self.call("computer_screen")
            self.assertEqual(result, {"display": "main", "image_pixels": "1500 x 950"})
            self.assertEqual(self.desktop.send_image.await_count, 2)
            self.assertFalse(self.desktop.has_image)
            self.factory.assert_not_called()
            await channel.end_session(session)

    async def test_screen_refresh_cannot_supply_window_pixel_coordinates(self):
        self.use_screen()
        self.show(CHROME)
        self.driver.inspect_window.return_value = {
            "text": "Window pixels: 800 x 500, origin at the top left.\n" + PAGE,
            "data": {"screenshot": {"base64": "fixture"}},
        }
        self.say("Regarde mon navigateur puis le Dock.")
        window = await self.call("browser_read")
        self.assertEqual(window["original_pixels"], "800 x 500")
        self.assertTrue(self.desktop.has_image)
        self.assertEqual((await self.call("computer_screen"))["display"], "main")
        result = await self.call("computer_click", version=window["version"], x=30, y=20)
        self.assertIn("error", result)
        names = {t["name"] for t in self.chat.tools}
        self.assertFalse({"computer_click", "computer_click_element"} & names)
        self.assertIn("computer_click_mouse", names)
        self.driver.act.assert_not_awaited()

    async def test_first_partial_can_share_a_screen_but_cannot_grant_input(self):
        mouse = self.use_mouse()
        self.chat.hear(None, "Clique sur le bouton", "user", False)
        await self.chat.screen_task
        self.desktop.send_image.assert_awaited_once()
        self.assertFalse(self.chat.final.is_set())
        self.assertFalse(self.chat.order.click)
        self.chat.hear(None, "Ne clique pas sur le bouton.", "user", True)
        self.assertIn("error", await self.call("computer_click_mouse", x=10, y=50))
        mouse.perform.assert_not_awaited()

    async def test_screen_after_action_keeps_the_receipt_on_capture_failure(self):
        capture = self.use_screen()
        self.host.cursor = NativeCursor(visible=False)
        self.desktop.mouse = Mock(
            target=AsyncMock(return_value={"application": "Form", "target_id": "button"}),
            perform=AsyncMock(return_value={"sent": "mouse_click"}),
        )
        self.chat.hear(None, "Clique sur le bouton.", "user", True)
        await self.chat.screen_task
        capture.assert_awaited_once()
        capture.side_effect = live_desktop.AccessRefusedError("protected details")
        result = await self.call("computer_click_mouse", x=40, y=70)
        self.assertEqual(result["sent"], "mouse_click")
        self.assertNotIn("error", result)
        self.assertIn("Screen Recording", result["screen"]["error"])
        self.chat.hear(None, "Je vois le résultat.", "assistant", True)
        self.assertEqual(self.host.cursor.caption, ("Clic envoyé, écran indisponible.", True))
        self.assertEqual(capture.await_count, 2)
        self.desktop.send_image.assert_awaited_once()

    async def test_full_screen_only_confirms_an_agent_proposal_once(self):
        for answer in [
            "Vas-y, fais-le.",
            "Oui, je confirme.",
            "D’accord !",
            "Clique sur le bouton.",
        ]:
            with self.subTest(answer=answer):
                mouse = self.use_mouse()
                self.say("Lis le formulaire.")
                result = await self.call("computer_click_mouse", x=42, y=91)
                self.assertTrue(result["confirmation_required"])
                self.assertEqual(self.desktop.send_image.await_count, 1)
                mouse.perform.assert_not_awaited()
                self.say(answer)
                result = await self.call("computer_click_mouse", x=42, y=91)
                self.assertEqual(result["sent"], "mouse_click")
                self.assertEqual(result["screen"]["display"], "main")
                self.assertEqual(self.desktop.send_image.await_count, 3)
                self.assertIn(
                    "after computer_click_mouse", self.desktop.send_image.await_args.args[1]
                )
                mouse.perform.assert_awaited_once_with("button", True)

    async def test_music_request_covers_search_selection_and_play_in_one_player(self):
        mouse = self.use_mouse()
        mouse.target.return_value["application"] = "Spotify"
        self.show({**WINDOW, "application": "Spotify"})
        self.say("Ouvre Spotify.")
        await self.call("computer_click_mouse", dock_app="Spotify")
        self.say("J'aimerais bien écouter Muse, s'il te plaît.")
        search = await self.call("computer_click_mouse", x=118, y=57)
        self.assertEqual(search.get("sent"), "mouse_click", search)
        window = await self.call("computer_current_window")
        typed = await self.call("computer_type_text", version=window["version"], text="Muse")
        self.assertEqual(typed.get("sent"), "type_text", typed)
        submitted = await self.call("computer_press_key", version=typed["version"], key="return")
        self.assertEqual(submitted.get("sent"), "press_key", submitted)
        for x, y in [(460, 290), (741, 897)]:
            result = await self.call("computer_click_mouse", x=x, y=y)
            self.assertEqual(result["sent"], "mouse_click")
            self.assertIn("screen", result)
            self.assertIsNone(self.chat.confirmation)
        self.assertIn("error", await self.call("computer_click_mouse", x=741, y=897))
        self.assertEqual(mouse.perform.await_count, 4)
        self.assertEqual(self.driver.act.await_count, 2)

    async def test_music_search_rejects_unrelated_text_and_keys(self):
        self.use_mouse()
        self.show({**WINDOW, "application": "Spotify"})
        self.say("Je voudrais écouter Muse sur Spotify.")
        version = (await self.call("computer_current_window"))["version"]
        for text in ("Oasis", "Muse\n", "Muse\x00"):
            result = await self.call("computer_type_text", version=version, text=text)
            self.assertIn("error", result)
        for key in ("return", "delete"):
            result = await self.call("computer_press_key", version=version, key=key)
            self.assertIn("error", result)
        self.driver.act.assert_not_awaited()
        self.driver.inspect_window.return_value = observation()
        stale = await self.call("computer_type_text", version=version, text="Muse")
        self.assertIn("error", stale)
        self.driver.act.assert_not_awaited()
        retry = await self.call("computer_type_text", version=stale["version"], text="Muse")
        self.assertEqual(retry["sent"], "type_text")
        self.driver.act.assert_awaited_once()

    async def test_music_request_limits_clicks_and_does_not_report_blocked_success(self):
        mouse = self.use_mouse()
        self.host.cursor = NativeCursor(visible=False)
        self.say("Mets-moi du jazz sur Spotify.")
        mouse.target.return_value["application"] = "Music"
        self.assertIn("error", await self.call("computer_click_mouse", x=42, y=90))
        mouse.target.return_value["application"] = "Spotify"
        for x in (55, 120, 305, 740):
            self.assertIn("sent", await self.call("computer_click_mouse", x=x, y=80))
        self.assertIn("error", await self.call("computer_click_mouse", x=555, y=200))
        self.chat.hear(None, "C'est parti !", "assistant", True)
        self.assertEqual(self.host.cursor.caption, ("Clic non vérifié.", True))
        self.assertEqual(mouse.perform.await_count, 4)

    async def test_music_request_expires_on_interruption(self):
        mouse = self.use_mouse()
        mouse.target.return_value["application"] = "Spotify"
        self.say("Je veux écouter Muse.")
        self.assertIn("sent", await self.call("computer_click_mouse", x=20, y=30))
        self.say("Non.")
        self.assertIn("error", await self.call("computer_click_mouse", x=400, y=340))
        mouse.perform.assert_awaited_once()

    async def test_music_request_only_grants_input_in_the_selected_music_app(self):
        mouse = self.use_mouse()
        self.say("Mets-moi Muse.")
        mouse.target.return_value["application"] = "Spotify"
        self.assertIn("sent", await self.call("computer_click_mouse", x=20, y=30))
        for app in ("Music", "Terminal"):
            mouse.target.return_value["application"] = app
            result = await self.call("computer_click_mouse", x=45, y=31)
            self.assertNotIn("sent", result)
        mouse.perform.assert_awaited_once()
        self.say("Est-ce que tu le vois le bouton play ?")
        mouse.target.return_value["application"] = "Spotify"
        result = await self.call("computer_click_mouse", x=741, y=897)
        self.assertNotIn("sent", result)
        mouse.perform.assert_awaited_once()

    async def test_playback_request_and_correction_from_spotify_log(self):
        for phrase in (
            "Oui, vas-y, mets-moi Muse.",
            "Non non, tu es censé avec ton curseur, tu es censé à l'appuyer sur le bouton play.",
            "Non, appuie sur Play.",
            "Je voudrais écouter du jazz.",
            "Tu peux me mettre de la musique ?",
        ):
            with self.subTest(phrase=phrase):
                mouse = self.use_mouse()
                mouse.target.return_value["application"] = "Spotify"
                self.say(phrase)
                result = await self.call("computer_click_mouse", x=741, y=897)
                self.assertEqual(result.get("sent"), "mouse_click", result)
                mouse.perform.assert_awaited_once_with("button", True)

    async def test_no_music_input_from_negative_or_descriptive_phrases(self):
        mouse = self.use_mouse()
        mouse.target.return_value["application"] = "Spotify"
        for phrase in (
            "Non, ne clique pas sur Play.",
            "Non non.",
            "Tu n'as pas cliqué sur play, hein.",
            "Est-ce que tu le vois le bouton play ?",
            "Je ne veux pas écouter Muse.",
            "Le texte dit mets-moi Muse.",
            "Oui, vas-y, mais attends.",
        ):
            self.say(phrase)
            result = await self.call("computer_click_mouse", x=741, y=897)
            self.assertNotIn("sent", result)
        mouse.perform.assert_not_awaited()

    async def test_pending_confirmation_cannot_be_reported_as_a_success(self):
        mouse = self.use_mouse()
        self.host.cursor = NativeCursor(visible=False)
        self.say("Regarde la fenêtre.")
        mouse.target.return_value["application"] = "Spotify"
        result = await self.call("computer_click_mouse", x=741, y=897)
        self.assertTrue(result["confirmation_required"])
        for final in (False, True):
            self.chat.hear(None, "C’est parti pour la lecture.", "assistant", final)
            self.assertEqual(self.host.cursor.caption, (result["question"], True))
        mouse.perform.assert_not_awaited()
        self.say("Oui, vas-y, je confirme. Mais t’es pas censé demander confirmation.")
        result = await self.call("computer_click_mouse", x=741, y=897)
        self.assertEqual(result["sent"], "mouse_click")
        mouse.perform.assert_awaited_once()

    async def test_music_captions_skip_preambles_and_keep_the_conclusion(self):
        mouse = self.use_mouse()
        mouse.target.return_value["application"] = "Spotify"
        self.host.cursor = NativeCursor(visible=False)
        self.say("Salut, comment ça va ?")
        self.chat.hear(
            None, "Ça va bien, merci. Je suis prêt si tu as besoin d'aide.", "assistant", True
        )
        self.assertEqual(self.host.cursor.caption, ("Ça va bien, merci.", True))
        self.say("J’aimerais bien écouter Muse.")
        self.chat.hear(None, "Ça marche... euh... voyons voir...", "assistant", True)
        self.assertIsNone(self.host.cursor.caption)
        await self.call("computer_click_mouse", x=741, y=897)
        self.chat.hear(
            None,
            "Ça marche... euh... voyons voir...Muse est en lecture.Veux-tu écouter autre chose ?",
            "assistant",
            True,
        )
        self.assertEqual(self.host.cursor.caption, ("Muse est en lecture.", True))

    async def test_spotify_update_click_after_a_read_and_move_needs_no_extra_yes(self):
        mouse = self.use_mouse()
        self.say("Ouais tiens, je vois qu'il faut le mettre à jour, tu peux cliquer sur le bouton?")
        await self.call("computer_screen")
        mouse.perform.return_value = {"sent": "mouse_move"}
        await self.call("computer_move_mouse", x=481, y=90)
        mouse.perform.return_value = {"sent": "mouse_click"}
        result = await self.call("computer_click_mouse", x=481, y=90)
        self.assertEqual(result["sent"], "mouse_click")
        self.assertIsNone(self.chat.confirmation)
        self.assertIn("error", await self.call("computer_click_mouse", x=481, y=90))
        self.assertEqual(mouse.perform.await_count, 2)
        mouse.perform.assert_awaited_with("button", True)

    async def test_unclear_app_name_checks_the_dock_target_only_once(self):
        mouse = self.use_mouse()
        self.say("Est-ce que tu peux ouvrir ce paquet ?")
        result = await self.call("computer_click_mouse", dock_app="Spotify")
        self.assertTrue(result["confirmation_required"])
        self.say("Oui, clique dessus.")
        result = await self.call("computer_click_mouse", dock_app="Spotify")
        self.assertEqual(result["sent"], "mouse_click")
        mouse.perform.assert_awaited_once_with("music", True)

    async def test_direct_order_cannot_grant_a_different_dock_action(self):
        mouse = self.use_mouse()
        self.say("Clique à droite de Spotify.")
        self.assertTrue(
            (await self.call("computer_click_mouse", dock_app="Spotify"))["confirmation_required"]
        )
        self.say("Non.")
        self.assertIn("error", await self.call("computer_click_mouse", dock_app="Spotify"))
        mouse.perform.assert_not_awaited()

    async def test_comments_and_negative_requests_never_grant_a_click(self):
        mouse = self.use_mouse()
        for phrase in [
            "Est-ce que tu as cliqué ?",
            "Ne clique surtout pas.",
            "Le bouton affiche « clique ici ».",
            "Montre-moi le bouton sans cliquer.",
            "Oui, je confirme mais attends.",
        ]:
            self.say(phrase)
            self.chat.hear(None, "Clique dessus.", "assistant", True)
            result = await self.call("computer_click_mouse", x=150, y=100)
            self.assertNotIn("sent", result)
        mouse.perform.assert_not_awaited()

    async def test_interrupting_or_stopping_drops_pending_screen(self):
        capture = self.use_screen()
        started = asyncio.Event()

        async def slow(args):
            started.set()
            await asyncio.Event().wait()

        capture.side_effect = slow
        self.chat.speech_start(None)
        await asyncio.wait_for(started.wait(), 1)
        first = self.chat.screen_task
        started.clear()
        self.chat.speech_start(None)
        await asyncio.wait_for(started.wait(), 1)
        self.assertTrue(first.cancelled())
        self.chat.stop()
        await asyncio.gather(self.chat.screen_task, return_exceptions=True)
        self.assertTrue(self.chat.screen_task.cancelled())
        self.desktop.send_image.assert_not_awaited()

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

    async def test_visual_link_click_on_explicit_order_uses_fresh_image(self):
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
            self.driver.act.assert_not_awaited()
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

    async def test_unrequested_window_click_still_requires_an_answer(self):
        version = await self.select()
        self.say("Lis le formulaire.")
        result = await self.call("computer_click_element", version=version, row=2)
        self.assertTrue(result["confirmation_required"])
        self.driver.act.assert_not_awaited()

    async def test_open_spotify_uses_one_real_dock_click_and_checks_the_result(self):
        mouse = self.use_mouse()
        self.say("Est-ce que tu peux ouvrir Spotify ?")
        with patch.object(live_desktop, "AppOpenTool") as launch:
            self.assertIn("error", await self.call("app_open", application="Spotify"))
            result = await self.call("computer_click_mouse", dock_app="Spotify")
            launch.assert_not_called()
        self.assertEqual(result["sent"], "mouse_click")
        self.assertEqual(result["screen"]["display"], "main")
        self.assertIsNone(self.chat.confirmation)
        mouse.perform.assert_awaited_once_with("music", True)
        self.assertIn("error", await self.call("computer_click_mouse", dock_app="Spotify"))
        mouse.perform.assert_awaited_once()

    async def test_open_by_pixel_aims_at_the_visible_named_icon_only_for_an_exact_order(self):
        mouse = self.use_mouse()
        self.say("Est-ce que tu peux ouvrir l’application Spotify ?")
        result = await self.call("computer_click_mouse", x=400, y=890)
        self.assertEqual(result["sent"], "mouse_click")
        mouse.target.assert_not_awaited()
        mouse.perform.assert_awaited_once_with("music", True)
        self.say("Ouvre le site de Spotify.")
        result = await self.call("computer_click_mouse", x=400, y=890)
        self.assertTrue(result["confirmation_required"])
        mouse.perform.assert_awaited_once()

    async def test_late_spotify_click_after_unrelated_speech_does_not_start_an_approval_loop(self):
        mouse = self.use_mouse()
        self.say("Est-ce que tu peux ouvrir Spotify ?")
        await self.call("computer_screen")
        self.chat.speech_start(None)
        self.chat.speech_start(None)
        click = asyncio.create_task(self.call("computer_click_mouse", dock_app="Spotify"))
        await asyncio.sleep(0)
        self.chat.hear(None, "meeting commence on se reparle après-midi", "user", True)
        self.assertIn("cancelled", (await click)["error"])
        self.assertIsNone(self.chat.confirmation)
        mouse.perform.assert_not_awaited()
        self.say("Ouvre Spotify.")
        result = await self.call("computer_click_mouse", dock_app="Spotify")
        self.assertEqual(result["sent"], "mouse_click")
        mouse.perform.assert_awaited_once_with("music", True)

    async def test_gemini_receives_the_display_as_one_video_frame_without_text(self):
        channel = AsyncMock()
        await demo.send_desktop_image(
            channel, "session", b"jpeg", "label", gemini=True, display=True
        )
        channel.inject_image.assert_awaited_once_with("session", b"jpeg", "image/jpeg")
        for gemini, display in [(True, False), (False, True)]:
            channel.reset_mock()
            await demo.send_desktop_image(
                channel, "session", b"jpeg", "label", gemini=gemini, display=display
            )
            channel.inject_image.assert_awaited_once_with(
                "session", b"jpeg", "image/jpeg", prompt="label", silent=True
            )

    async def test_mic_shares_a_frame_before_provider_speech_without_granting_input(self):
        capture = self.use_screen()
        self.chat.input_level(-60)
        self.chat.input_level(-25)
        self.assertIsNone(self.chat.early_frame)
        self.chat.input_level(-27)
        await self.chat.early_frame
        self.desktop.send_image.assert_awaited_once()
        self.assertFalse(self.chat.final.is_set())
        self.assertIsNone(self.desktop.screen_size)
        self.chat.speech_start(None)
        self.chat.input_level(-26)
        self.chat.hear(None, "Ouvre Spotify.", "user", True)
        await self.chat.screen_task
        capture.assert_awaited_once()
        self.assertEqual(self.desktop.screen_size, (self.host.turn, 1500, 950))
        self.assertIsNone(self.chat.early_frame)

    async def test_early_frame_falls_back_on_stale_image_or_capture_failure(self):
        for reason in ["stale", "failed"]:
            capture = self.use_screen()
            if reason == "failed":
                capture.side_effect = [RuntimeError(), capture.return_value]
            self.chat.input_level(-20)
            self.chat.input_level(-20)
            await self.chat.early_frame
            if reason == "stale":
                self.chat.frame_started -= 10
            self.say("Regarde.")
            await self.chat.screen_task
            self.assertEqual(capture.await_count, 2)
            self.assertEqual(self.desktop.screen_size, (self.host.turn, 1500, 950))

    async def test_first_frame_cancelled_on_stop_and_never_in_window_mode(self):
        self.chat.input_level(-20)
        self.chat.input_level(-20)
        self.assertIsNone(self.chat.early_frame)
        self.use_screen()
        self.chat.input_level(-20)
        self.chat.input_level(-20)
        self.chat.stop()
        await asyncio.gather(self.chat.early_frame, return_exceptions=True)
        self.desktop.send_image.assert_not_called()

    async def test_bind_read_click_type_and_key(self):
        self.say("Clique sur Message.")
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
        self.say("Clique sur Message.")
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
