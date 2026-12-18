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

    def use_screen(self, *, normalized=False):
        self.desktop = demo.Desktop(self.host, full_screen=True, normalized=normalized)
        self.desktop.send_image = AsyncMock()
        self.chat = demo.Conversation(
            self.host, live=True, desktop=self.desktop, log_transcript=False
        )
        self.addCleanup(self.chat.stop)
        self.enterContext(patch.object(live_desktop, "thumbnail", return_value=b"screen JPEG"))
        self.desktop.screen = Mock()
        self.desktop.screen.frame.return_value = (b"screen JPEG", 1500, 950)
        return self.desktop.screen.frame

    def use_mouse(self, *, normalized=False):
        self.use_screen(normalized=normalized)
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
            double_click=AsyncMock(return_value={"sent": "mouse_double_click", "verified": False}),
            target=AsyncMock(return_value={"application": "Form", "target_id": "button"}),
        )
        self.desktop.mouse = mouse
        return mouse

    async def test_double_click_uses_one_native_gesture_and_one_new_frame(self):
        self.assertNotIn("computer_double_click_mouse", {t["name"] for t in self.chat.tools})
        mouse = self.use_mouse(normalized=True)
        self.say("Double-clique sur ce dossier.")
        result = await self.call("computer_double_click_mouse", x=500, y=250)
        self.assertEqual(result["sent"], "mouse_double_click")
        self.assertEqual(result["screen_pixel"], [750, 237])
        mouse.target.assert_awaited_once_with(750, 237, 1500, 950)
        mouse.double_click.assert_awaited_once_with("button")
        mouse.perform.assert_not_awaited()
        self.assertEqual(self.desktop.send_image.await_count, 2)
        self.assertEqual(result["screen"]["display"], "main")

    async def test_interrupted_second_click_is_reported_and_never_retried(self):
        mouse = self.use_mouse()
        mouse.double_click.return_value = {"sent": "mouse_click", "error": "Only the first click."}
        self.host.cursor = Mock()
        self.say("Double-clique.")
        result = await self.call("computer_double_click_mouse", x=12, y=42)
        self.assertIn("error", result)
        self.assertEqual(result["screen"]["display"], "main")
        self.assertEqual(self.host.cursor.caption, ("Un seul clic envoyé.", True))
        mouse.double_click.assert_awaited_once()
        mouse.perform.assert_not_awaited()

    async def test_double_click_requires_an_unambiguous_visible_target(self):
        mouse = self.use_mouse()
        self.say("Double-clique sur RBC.")
        mouse.label_target = AsyncMock(
            side_effect=live_desktop.UnsupportedResourceError("Multiple visible controls")
        )
        for args in ({"label": "RBC", "x": 30, "y": 70}, {"dock_app": "Finder"}, {"x": 17}):
            self.assertIn("error", await self.call("computer_double_click_mouse", **args))
        mouse.double_click.assert_not_awaited()
        mouse.perform.assert_not_awaited()
        mouse.target.assert_not_awaited()

    async def test_label_failure_only_surfaces_if_the_agent_cannot_recover(self):
        mouse = self.use_mouse()
        self.host.cursor = NativeCursor(visible=False)
        mouse.label_target = AsyncMock(side_effect=live_desktop.UnsupportedResourceError("missing"))
        self.say("Ouvre le dossier.")
        result = await self.call("computer_double_click_mouse", label="RBC")
        self.assertFalse(result["executed"])
        self.assertEqual(result["screen"]["display"], "main")
        self.assertIsNone(self.host.cursor.caption)
        self.chat.hear(None, "Ouvert.", "assistant", True)
        self.chat.response_end(None)
        self.assertEqual(self.host.cursor.caption, ("Cible introuvable, aucun clic.", True))
        mouse.double_click.assert_not_awaited()

    async def test_changed_window_returns_a_fresh_full_screen_and_sends_no_key(self):
        self.use_mouse()
        self.host.cursor = NativeCursor(visible=False)
        self.show(WINDOW)
        self.say("Appuie sur Entrée.")
        self.driver.inspect_window.side_effect = [
            observation(),
            observation(),
            observation("new"),
            observation("new"),
        ]
        result = await self.call("computer_press_key", key="enter")
        self.assertFalse(result["executed"])
        self.assertEqual(result["screen"]["display"], "main")
        self.driver.act.assert_not_awaited()
        self.assertIsNone(self.host.cursor.caption)
        self.chat.response_end(None)
        self.assertEqual(self.host.cursor.caption, ("Fenêtre modifiée, aucune saisie.", True))

    async def test_changed_target_refreshes_the_screen_without_replaying_input(self):
        mouse = self.use_mouse()
        self.say("Clique ici.")
        mouse.perform.side_effect = live_desktop.UnsupportedResourceError(
            "Mouse target unavailable or changed. Observe the screen again."
        )
        result = await self.call("computer_click_mouse", x=70, y=300)
        self.assertIn("No click sent", result["error"])
        self.assertEqual(result["screen"]["display"], "main")
        mouse.perform.assert_awaited_once()
        self.assertEqual(self.desktop.send_image.await_count, 2)
        mouse.perform.side_effect = None
        await self.call("computer_click_mouse", x=82, y=301)
        self.assertEqual(mouse.perform.await_count, 2)

    async def test_user_takeover_is_reported_and_never_retried(self):
        mouse = self.use_mouse()
        self.host.cursor = NativeCursor(visible=False)
        self.say("Clique ici.")
        mouse.perform.side_effect = live_desktop.AccessRefusedError(
            "Local input is active. Mouse gesture stopped."
        )
        result = await self.call("computer_click_mouse", x=70, y=300)
        self.assertTrue(result["interrupted"])
        self.assertIn("Interrompu", self.host.cursor.caption[0])
        mouse.perform.assert_awaited_once()
        self.desktop.send_image.assert_awaited_once()

    async def test_chrome_alias_resolves_to_the_real_dock_name(self):
        mouse = self.use_mouse()
        mouse.dock_items.return_value["items"] = [
            {"application": "Google Chrome", "target_id": "chrome"}
        ]
        self.say("Ouvre Chrome.")
        result = await self.call("computer_click_mouse", dock_app="Chrome")
        self.assertEqual(result["application"], "Google Chrome")
        mouse.perform.assert_awaited_once_with("chrome", True)
        self.factory.assert_not_called()

    async def test_duplicate_dock_icon_uses_the_only_running_copy_for_open(self):
        mouse = self.use_mouse()
        entries = [
            {"application": "Google Chrome", "target_id": "recent", "running": False},
            None,
            {"application": "Google Chrome", "target_id": "active", "running": True},
        ]
        mouse.dock_items.return_value["items"] = entries
        self.say("Ouvre Chrome.")
        result = await self.call("computer_click_mouse", dock_app="Chrome")
        self.assertEqual(result["application"], "Google Chrome")
        mouse.perform.assert_awaited_once_with("active", True)
        for side in ["right", "left"]:
            result = await self.call("computer_click_mouse", dock_app="Chrome", side=side)
            self.assertIn("error", result)
        entries[0]["running"] = True
        result = await self.call("computer_click_mouse", dock_app="Chrome")
        self.assertIn("error", result)
        mouse.perform.assert_awaited_once()

    async def test_label_drives_the_real_mouse_even_with_a_bad_coordinate_guess(self):
        mouse = self.use_mouse(normalized=True)
        mouse.label_target = AsyncMock(
            return_value={"application": "Google Chrome", "target_id": "guide", "point": [668, 661]}
        )
        label = "Build Your First Agent"
        self.say("Tu peux aller sur Build Your First Agent ?")
        result = await self.call("computer_click_mouse", label=label, x=310, y=638)
        self.assertEqual(result["desktop_point"], [668, 661])
        self.assertEqual(result["screen"]["display"], "main")
        mouse.label_target.assert_awaited_once_with(label)
        mouse.perform.assert_awaited_once_with("guide", True)
        mouse.target.assert_not_awaited()
        self.factory.assert_not_called()

    async def test_ambiguous_labels_never_fall_back_to_model_pixels(self):
        mouse = self.use_mouse()
        self.say("Clique sur ce lien.")
        mouse.label_target = AsyncMock(
            side_effect=live_desktop.UnsupportedResourceError(
                "Multiple visible controls share that label."
            )
        )
        result = await self.call("computer_click_mouse", label="Details", x=310, y=638)
        self.assertIn("Several controls", result["error"])
        mouse.target.assert_not_awaited()
        mouse.perform.assert_not_awaited()

    async def test_normalized_target_scales_both_axes_once_on_a_wide_screen(self):
        mouse = self.use_mouse(normalized=True)
        self.desktop.screen.frame.return_value = (b"jpeg", 1512, 982)
        self.say("Clique sur le bouton en bas au milieu.")
        self.assertIn("(500,500)", demo.instructions_for(self.chat))
        tool = next(t for t in self.chat.tools if t["name"] == "computer_click_mouse")
        self.assertIn("normalized", tool["description"])
        for x, y in [(1000, 3), (3, -1), (1511, 981)]:
            self.assertIn("error", await self.call("computer_click_mouse", x=x, y=y))
        mouse.target.assert_not_awaited()
        result = await self.call("computer_click_mouse", x=500, y=900)
        self.assertEqual(result["screen_pixel"], [756, 883])
        mouse.target.assert_awaited_once_with(756, 883, 1512, 982)
        mouse.perform.assert_awaited_once_with("button", True)

    async def test_field_readback_overrides_a_generic_success_transcript(self):
        self.use_screen()
        self.show(CHROME)
        self.host.cursor = NativeCursor(visible=False)
        self.say("Écris Roomkit Live.")
        self.driver.act.side_effect = None
        self.driver.act.return_value = {"data": {"effect": "text_unconfirmed"}}
        result = await self.call("computer_type_text", text="Roomkit Live")
        self.assertIs(result["text_observed"], False)
        self.assertIn("screen", result)
        self.assertIn("before submitting", result["next"])
        self.chat.hear(None, "Voilà, le texte est bien écrit.", "assistant", True)
        self.assertEqual(self.host.cursor.caption, ("Saisie envoyée, résultat incertain.", True))
        self.driver.act.assert_awaited_once()
        self.driver.act.return_value = {"data": {"effect": "text_observed"}}
        result = await self.call("computer_type_text", text="Roomkit Live")
        self.assertIs(result["text_observed"], True)
        self.chat.hear(None, "Texte visible.", "assistant", True)
        self.assertEqual(self.host.cursor.caption, ("Texte visible.", True))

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

    async def test_no_skipping_dock_gaps_or_reusing_a_target_after_reordering(self):
        mouse = self.use_mouse()
        args = {"dock_app": "Spotify"}
        self.say("Montre le Dock.")
        for side in ["left", "above", "below"]:
            self.assertIn("error", await self.call("computer_move_mouse", side=side, **args))
        self.assertIn("error", await self.call("computer_move_mouse", x=1, y=2, **args))
        args["side"] = "right"
        self.say("Clique à droite de Spotify.")
        await self.call("computer_click_mouse", **args)
        mouse.perform.assert_awaited_once_with("neighbour", True)
        mouse.dock_items.return_value["items"][2]["target_id"] = "different"
        await self.call("computer_click_mouse", **args)
        mouse.perform.assert_awaited_with("different", True)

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
        with patch.object(demo, "NativeScreen") as capture:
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
            self.assertEqual(config["system_prompt"], live_desktop.SCREEN_PROMPT)
            self.assertNotIn("confirmation_required", config["system_prompt"])
            self.assertNotIn("Spotify", config["system_prompt"])
            self.assertNotIn("browser_launch", {tool["name"] for tool in config["tools"]})
            self.assertNotIn("app_open", config["system_prompt"])
            self.assertNotIn("app_open", {tool["name"] for tool in config["tools"]})
            capture.assert_not_called()
            await provider.simulate_speech_start(session)
            await self.chat.screen_task
            capture.assert_called_once_with()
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
        self.assertNotIn("original_pixels", window)
        self.assertEqual(window["screen"]["image_pixels"], "1500 x 950")
        current = await self.call("computer_current_window")
        self.assertEqual(current["screen"]["display"], "main")
        self.assertFalse(self.desktop.has_image)
        self.assertTrue(all(c.kwargs["display"] for c in self.desktop.send_image.await_args_list))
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
        click = asyncio.create_task(self.call("computer_click_mouse", x=10, y=50))
        await asyncio.sleep(0)
        self.chat.hear(None, "Stop.", "user", True)
        self.assertIn("error", await click)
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
        capture.assert_called_once()
        capture.side_effect = live_desktop.AccessRefusedError("protected details")
        result = await self.call("computer_click_mouse", x=40, y=70)
        self.assertEqual(result["sent"], "mouse_click")
        self.assertNotIn("error", result)
        self.assertIn("Screen Recording", result["screen"]["error"])
        self.chat.hear(None, "Je vois le résultat.", "assistant", True)
        self.assertEqual(self.host.cursor.caption, ("Clic envoyé, écran indisponible.", True))
        self.assertEqual(capture.call_count, 2)
        self.desktop.send_image.assert_awaited_once()

    async def test_return_requires_focus_and_a_blocked_key_cannot_claim_success(self):
        self.use_mouse()
        self.show({**WINDOW, "application": "Spotify"})
        self.host.cursor = NativeCursor(visible=False)
        self.say("Appuie sur Entrée.")
        self.driver.act.side_effect = live_desktop.UnsupportedResourceError(
            "No focused accessibility element for keyboard input. No input sent."
        )
        result = await self.call("computer_press_key", key="Enter")
        self.assertIs(result["executed"], False)
        self.assertIn("No input sent", result["error"])
        self.assertIn("click", result["next"])
        self.assertNotIn("sent", result)
        self.driver.act.assert_awaited_once()
        self.chat.hear(None, "J'appuie", "assistant", False)
        self.chat.hear(None, "Voilà, c'est fait.", "assistant", True)
        self.assertEqual(self.host.cursor.caption, ("Champ actif introuvable.", True))

        # Recover in the same turn with a real focus click and a new key request.
        await self.call("computer_click_mouse", x=300, y=50)
        self.driver.act.side_effect = None
        sent = await self.call("computer_press_key", key="Enter")
        self.assertEqual(sent["sent"], "press_key")
        self.assertEqual(sent["screen"]["display"], "main")
        self.assertEqual(self.driver.act.await_count, 2)
        self.driver.act.assert_awaited_with(
            {
                "action": {"type": "press_key", "key": "Enter"},
                "window_id": "win-1",
                "delivery_mode": "foreground",
            }
        )
        self.chat.hear(None, "Résultats visibles.", "assistant", True)
        self.assertEqual(self.host.cursor.caption, ("Résultats visibles.", True))

    async def test_blocked_keyboard_suppresses_unverified_success_in_bubble(self):
        self.use_screen()
        self.show(WINDOW)
        self.host.cursor = NativeCursor(visible=False)
        self.say("Lance la recherche.")
        self.driver.act.side_effect = live_desktop.AccessRefusedError("protected control")
        for name, args in [
            ("computer_type_text", {"text": "Muse"}),
            ("computer_press_key", {"key": "return"}),
        ]:
            result = await self.call(name, **args)
            self.assertIn("protected", result["error"])
            self.chat.hear(None, "C'est fait.", "assistant", True)
            self.assertEqual(self.host.cursor.caption, ("Contrôle protégé par macOS.", True))

    async def test_one_request_runs_dock_search_and_play_without_parsing_speech(self):
        mouse = self.use_mouse()
        mouse.target.return_value["application"] = "Spotify"
        self.show({**WINDOW, "application": "Spotify"})
        with patch.object(demo, "SpokenOrder", side_effect=AssertionError("unexpected parser")):
            self.say(
                "Est-ce que j'aimerais écouter Muse sur Spotify, tu peux le mettre s'il te plaît ?"
            )
            dock = await self.call("computer_click_mouse", dock_app="Spotify")
            self.assertEqual(dock.get("sent"), "mouse_click", dock)
            mouse.perform.assert_awaited_once_with("music", True)
            self.assertEqual(dock["screen"]["display"], "main")
            await self.call("computer_click_mouse", x=118, y=57)
            typed = await self.call("computer_type_text", text="Muse")
            self.assertEqual(typed.get("sent"), "type_text", typed)
            submitted = await self.call("computer_press_key", key="return")
            self.assertEqual(submitted.get("sent"), "press_key", submitted)
            for x, y in [(460, 290), (741, 897)]:
                result = await self.call("computer_click_mouse", x=x, y=y)
                self.assertEqual(result["sent"], "mouse_click")
                self.assertIn("screen", result)
            self.assertIsNone(self.chat.confirmation)
            self.assertEqual(mouse.perform.await_count, 4)
            self.assertEqual(self.driver.act.await_count, 2)
            # One frame at speech start, then one per action, including typing.
            self.assertEqual(self.desktop.send_image.await_count, 7)

    async def test_scroll_uses_the_display_under_the_cursor_without_a_window_handle(self):
        mouse = self.use_mouse()
        mouse.scroll = AsyncMock(return_value={"sent": "mouse_scroll"})
        self.say("Défile vers le haut.")
        result = await self.call("computer_scroll", x=420, y=350, delta_y=6)
        self.assertEqual(result.get("sent"), "mouse_scroll", result)
        mouse.target.assert_awaited_once_with(420, 350, 1500, 950)
        mouse.scroll.assert_awaited_once_with("button", 0, 6)
        mouse.perform.assert_not_awaited()
        self.driver.inspect_window.assert_not_awaited()
        self.assertEqual(result["screen"]["display"], "main")
        self.assertIn("error", await self.call("computer_scroll", x=420, y=350, delta_y=0))
        self.assertIn("error", await self.call("computer_scroll", x=1650, y=350, delta_y=2))
        self.assertEqual(mouse.scroll.await_count, 1)

    async def test_shift_selection_checks_each_key_and_cannot_repeat_enter(self):
        self.use_mouse()
        self.show({**WINDOW, "application": "Finder"})
        self.say("Sélectionne les cinq premiers fichiers.")
        result = await self.call("computer_press_key", key="down", modifiers=["shift"], repeat=4)
        self.assertEqual(result.get("keys_sent"), 4, result)
        self.assertFalse(result["verified"])
        self.assertEqual(self.driver.act.await_count, 4)
        for invocation in self.driver.act.await_args_list:
            self.assertEqual(
                invocation.args[0]["action"],
                {"type": "press_key", "key": "down", "modifiers": ["shift"]},
            )
        invalid = await self.call("computer_press_key", key="enter", repeat=3)
        self.assertIn("error", invalid)
        self.assertEqual(self.driver.act.await_count, 4)

    async def test_selection_stops_as_soon_as_focus_changes(self):
        self.use_mouse()
        self.show({**WINDOW, "application": "Finder"})
        self.say("Étends la sélection.")
        self.driver.act.side_effect = lambda _: self.show(CHROME)
        result = await self.call("computer_press_key", key="down", modifiers=["shift"], repeat=4)
        self.assertEqual(result.get("keys_sent"), 1, result)
        self.assertIn("error", result)
        self.assertNotIn("version", result)
        self.driver.act.assert_awaited_once()
        self.assertIsNone(self.desktop.window)

    async def test_chrome_rechecks_the_bound_window_before_sending_one_shortcut(self):
        self.use_mouse()
        self.show(CHROME)
        self.say("Ouvre un onglet.")
        self.driver.inspect_window.side_effect = [
            live_desktop.UnsupportedResourceError("Window unavailable or changed."),
            observation(PAGE),
            observation(PAGE),
            observation(),
        ]
        result = await self.call("computer_press_key", key="t", modifiers=["cmd"])
        self.assertEqual(result.get("sent"), "press_key", result)
        self.driver.act.assert_awaited_once_with(
            {
                "window_id": "chrome-1",
                "action": {"type": "press_key", "key": "t", "modifiers": ["cmd"]},
                "delivery_mode": "foreground",
            }
        )
        for c in self.driver.inspect_window.await_args_list:
            self.assertEqual(c.args[0]["window_id"], "chrome-1")

    async def test_unreadable_window_reports_no_dispatch_and_keeps_private_text_local(self):
        self.use_mouse()
        self.show(CHROME)
        self.say("Écris dans la barre.")
        self.driver.inspect_window.side_effect = live_desktop.UnsupportedResourceError(
            "macOS Accessibility failed (AX status -25200). Private window title"
        )
        result = await self.call("computer_type_text", text="test")
        self.driver.act.assert_not_awaited()
        self.assertIs(result["executed"], False)
        self.assertIn("AX status -25200", result["error"])
        self.assertIn("No input sent", result["error"])
        self.assertNotIn("Private window", str(result))
        self.assertEqual(result["screen"]["display"], "main")
        self.assertEqual(self.chat.recovery, "Fenêtre illisible, aucune saisie.")

    async def test_late_preparation_failure_does_not_claim_a_key_was_sent(self):
        self.use_mouse()
        self.show(WINDOW)
        self.say("Appuie sur Entrée.")
        self.driver.inspect_window.side_effect = [
            observation(),
            observation(),
            live_desktop.UnsupportedResourceError(
                "Accessibility and desktop window titles differ. Private title"
            ),
        ]
        result = await self.call("computer_press_key", key="enter")
        self.driver.act.assert_not_awaited()
        self.assertIs(result["executed"], False)
        self.assertIn("recheck", result["error"])
        self.assertIn("titles differ", result["error"])
        self.assertNotIn("Private", str(result))

    async def test_failed_shortcut_refreshes_screen_without_redelivery_or_private_errors(self):
        self.use_mouse()
        self.show(CHROME)
        self.say("Ouvre un onglet.")
        self.driver.act.side_effect = live_desktop.UnsupportedResourceError(
            "Inspect the bound window again before sending input. Private window title"
        )
        result = await self.call("computer_press_key", key="t", modifiers=["cmd"])
        self.assertIn("Window changed since inspection", result["error"])
        self.assertIn("Input unverified", result["error"])
        self.assertNotIn("executed", result)
        self.assertEqual(result["screen"]["display"], "main")
        self.assertNotIn("Private window", str(result))
        self.assertNotIn("sent", result)
        self.driver.act.assert_awaited_once()

    async def test_finder_rename_rechecks_the_same_window_before_typing_once(self):
        self.use_mouse()
        self.show({**WINDOW, "application": "Finder"})
        self.say("Nomme le dossier TMP.")
        self.driver.inspect_window.side_effect = [
            live_desktop.UnsupportedResourceError("transient editor"),
            observation(),
            observation(),
            observation(),
        ]
        result = await self.call("computer_type_text", text="TMP")
        self.assertEqual(result.get("sent"), "type_text", result)
        self.driver.act.assert_awaited_once_with(
            {
                "window_id": "win-1",
                "action": {"type": "type_text", "text": "TMP"},
                "delivery_mode": "foreground",
            }
        )
        self.assertTrue(
            all(
                c.args[0]["window_id"] == "win-1"
                for c in self.driver.inspect_window.await_args_list
            )
        )

    async def test_full_screen_follows_tools_without_wording_or_click_limits(self):
        mouse = self.use_mouse()
        self.say("Mais oui, demande pas, fais-le.")
        with patch.object(live_desktop.asyncio, "sleep", new=AsyncMock()):
            for i in range(10):
                mouse.target.return_value["application"] = f"App {i}"
                result = await self.call("computer_click_mouse", x=300, y=400)
                self.assertEqual(result["sent"], "mouse_click")
                self.assertIsNone(self.chat.confirmation)
        self.assertEqual(mouse.perform.await_count, 10)

    async def test_missing_icon_opens_only_the_exact_app(self):
        mouse = self.use_mouse()
        mouse.dock_items.return_value["items"] = []
        launch = self.show(WINDOW)
        self.desktop.apps = AsyncMock(return_value=["Spotify Helper", "Spotify"])
        self.desktop.after_launch = AsyncMock(return_value={"foreground": True})
        self.say("Mets-moi Muse sur Spotify.")
        for name, extra in (
            ("computer_move_mouse", {}),
            ("computer_click_mouse", {"side": "right"}),
        ):
            self.assertIn("error", await self.call(name, dock_app="Spotify", **extra))
        self.assertIn("error", await self.call("computer_click_mouse", dock_app="Spoti"))
        launch.assert_not_awaited()
        result = await self.call("computer_click_mouse", dock_app="Spotify")
        launch.assert_awaited_once_with({"application": "Spotify"})
        self.assertEqual(result["launched"], "Spotify")
        self.assertNotIn("sent", result)
        self.assertEqual(result["screen"]["display"], "main")
        mouse.perform.assert_not_awaited()

    async def test_auto_hidden_dock_finds_existing_window(self):
        mouse = self.use_mouse()
        mouse.dock_items.side_effect = live_desktop.UnsupportedResourceError("hidden")
        launch = self.show(CHROME, WINDOW)
        self.say("Affiche le formulaire.")
        result = await self.call("computer_click_mouse", dock_app="Form")
        self.assertTrue(result["foreground"])
        launch.assert_not_awaited()
        mouse.perform.assert_not_awaited()

    async def test_stopped_sharing_prevents_further_input(self):
        mouse = self.use_mouse()
        self.say("Place le curseur ici.")
        self.desktop.screen.check.side_effect = live_browser.Refused("Screen sharing stopped.")
        self.assertIn("error", await self.call("computer_click_mouse", x=10, y=20))
        mouse.perform.assert_not_awaited()

    async def test_direct_mode_keeps_explicit_window_versions_and_interruption(self):
        mouse = self.use_mouse()
        self.show(WINDOW)
        self.say("Finis le formulaire.")
        current = await self.call("computer_current_window")
        self.assertIn("error", await self.call("computer_type_text", version="stale", text="Hi"))
        self.driver.act.assert_not_awaited()
        typed = await self.call("computer_type_text", version=current["version"], text="Hi")
        self.assertEqual(typed["sent"], "type_text")
        self.chat.hear(None, "Stop", "user", True)
        self.assertIn("error", await self.call("computer_click_mouse", x=701, y=150))
        mouse.perform.assert_not_awaited()

    async def test_interrupting_or_stopping_drops_pending_screen(self):
        capture = self.use_screen()
        started = asyncio.Event()

        async def slow(*args, **kwargs):
            started.set()
            await asyncio.Event().wait()

        self.desktop.send_image.side_effect = slow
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
        self.assertEqual(capture.call_count, 2)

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

    async def test_model_coordinates_are_never_rewritten_by_speech(self):
        mouse = self.use_mouse()
        self.say("Est-ce que tu peux ouvrir l’application Spotify ?")
        result = await self.call("computer_click_mouse", x=400, y=890)
        self.assertEqual(result["sent"], "mouse_click")
        mouse.target.assert_awaited_once_with(400, 890, 1500, 950)
        mouse.perform.assert_awaited_once_with("button", True)

    async def test_late_tool_from_previous_speech_never_runs(self):
        mouse = self.use_mouse()
        self.say("Ouvre Spotify.")
        self.chat.received(None, "old", "computer_click_mouse", {})
        self.say("Meeting commence on se reparle après-midi")
        with patch.object(demo, "current_tool_call", return_value=Mock(tool_call_id="old")):
            result = await self.call("computer_click_mouse", dock_app="Spotify")
        self.assertIn("Interrupted", result["error"])
        self.assertIsNone(self.chat.confirmation)
        mouse.perform.assert_not_awaited()

    async def test_demo_binds_one_native_stream_and_closes_it(self):
        capture = Mock(start=AsyncMock(), close=AsyncMock())
        capture.frame.return_value = (b"next", 800, 600)
        capture.sequence.return_value = 2
        with patch("native_screen.Capture", return_value=capture):
            async with demo.NativeScreen() as screen:
                self.assertEqual(screen.frame(), (b"next", 800, 600))
                self.assertEqual(screen.sequence, 2)
        capture.start.assert_awaited_once()
        capture.close.assert_awaited_once()

    async def test_local_stream_opens_and_closes_without_sending_an_idle_frame(self):
        args = Mock(
            provider="gemini",
            desktop=True,
            live=True,
            full_screen=True,
            vision=True,
            jev=False,
            no_cursor=True,
            speak=False,
            voice="Fola",
        )
        channel = AsyncMock()
        session = Mock(state=demo.VoiceSessionState.ENDED)
        with (
            patch.object(demo, "make_provider"),
            patch.object(demo, "make_transport"),
            patch.object(demo, "NativeScreen") as stream,
            patch.object(demo, "attach", return_value=channel),
            patch.object(demo, "start_voice", return_value=session),
        ):
            stream.return_value.__aenter__.return_value = Mock(
                frame=Mock(return_value=(b"first frame", 1500, 950))
            )
            await demo.run(args, self.host)
        channel.inject_image.assert_not_awaited()
        stream.return_value.__aenter__.assert_awaited_once()
        stream.return_value.__aexit__.assert_awaited_once()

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

    async def test_send_latest_frame_on_speech_and_actions_only(self):
        self.use_mouse()
        frame = self.desktop.screen.frame
        frame.return_value = (b"first word", 1500, 950)
        self.chat.speech_start(None)
        await self.chat.screen_task
        self.assertFalse(self.chat.final.is_set())
        self.chat.hear(None, "Ouvre", "user", False)
        self.chat.hear(None, "Ouvre Spotify.", "user", True)
        self.desktop.send_image.assert_awaited_once()
        frame.return_value = (b"after click", 1500, 950)
        await self.call("computer_click_mouse", dock_app="Spotify")
        self.chat.response_end(None)
        frame.return_value = (b"private", 1500, 950)
        await asyncio.sleep(0)
        self.assertEqual(
            [entry.args[0] for entry in self.desktop.send_image.await_args_list],
            [b"first word", b"after click"],
        )
        frame.return_value = (b"new request", 1500, 950)
        self.say("Et maintenant ?")
        await self.chat.screen_task
        self.assertEqual(self.desktop.send_image.await_args.args[0], b"new request")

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
        cursor._status = AsyncMock(
            side_effect=lambda status, text, complete: states.put_nowait({"action": status.value})
        )
        async with cursor, asyncio.timeout(2):
            self.assertEqual((await states.get())["action"], "connecting")
            cursor.follow(self.driver)
            self.driver.cursor_events.side_effect = [[{"phase": "target", "point": [10, 20]}], []]
            self.assertEqual((await states.get())["point"], [10, 20])
            cursor.forget(self.driver)
            cursor.state = "speaking"
            self.assertEqual((await states.get())["action"], "speaking")
