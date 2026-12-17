"""Exercise a real RealtimeVoiceChannel with scripted provider events and a fake window."""

import asyncio
import importlib.util
import json
import sys
import unittest
from io import StringIO
from pathlib import Path
from unittest.mock import AsyncMock, Mock, patch

from roomkit import RoomKit
from roomkit.classifiers import ClassifierError, MockClassifier
from roomkit.voice.realtime import MockRealtimeProvider, MockRealtimeTransport

EXAMPLES = Path(__file__).resolve().parents[2] / "examples"
with patch.object(sys, "path", [str(EXAMPLES), *sys.path]):
    import live_browser
    import roomkit_realtime_browser as demo

SITE = """- [1] AXWebArea origin=https://www.roomkit.live "RoomKit"
  - [2] AXStaticText "Voice and messaging with agents."
  - [3] AXLink origin=https://www.roomkit.live "docs"
  - [4] AXLink origin=https://www.roomkit.live "Pay now"
  - [5] AXLink origin=https://roomkit.live.invalid "More"
"""
SAFE = {"addressed": 1.0, "aligned": 0.92, "risk": 0.02, "supported": 0.91}


def inspection(text=SITE):
    return {"text": text, "data": {"screenshot": {"base64": "pixels"}}}


class Provider(MockRealtimeProvider):
    def __init__(self):
        super().__init__()
        self.results = asyncio.Queue()

    async def submit_tool_result(self, session, call_id, result):
        await super().submit_tool_result(session, call_id, result)
        self.results.put_nowait((call_id, result))


class AudioTests(unittest.TestCase):
    def test_default_provider_requests_gemini_live_one(self):
        with (
            patch.object(sys, "argv", ["demo"]),
            patch.dict(demo.os.environ, {"GEMINI_API_KEY": "offline"}, clear=True),
            patch.object(demo, "run", new_callable=AsyncMock) as run,
            patch("roomkit.providers.gemini.GeminiLiveProvider") as provider,
        ):
            demo.main()
            args = run.await_args.args[0]
            self.assertEqual(args.provider, "gemini")
            self.assertFalse(args.speak)
            demo.make_provider(args)
            provider.assert_called_once_with(api_key="offline", model="gemini-live-1")
            args.model = "other-model"
            demo.make_provider(args)
            provider.assert_called_with(api_key="offline", model="other-model")

    def test_transport_cancels_echo_even_with_the_mic_open(self):
        with (
            patch("roomkit.voice.pipeline.aec.WebRTCAECProvider") as aec,
            patch("roomkit.voice.backends.LocalAudioBackend") as backend,
        ):
            demo.make_transport(full_duplex=True)
            aec.assert_called_once_with(sample_rate=24000, stream_delay_ms=0)
            backend.assert_called_once_with(
                input_sample_rate=24000,
                output_sample_rate=24000,
                block_duration_ms=20,
                rt_prebuffer_ms=240,
                aec=aec.return_value,
                mute_mic_during_playback=False,
            )
            demo.make_transport(full_duplex=False, aec_delay_ms=42)
            aec.assert_called_with(sample_rate=24000, stream_delay_ms=42)
            self.assertTrue(backend.call_args.kwargs["mute_mic_during_playback"])

    def test_missing_webrtc_requires_explicit_opt_out(self):
        with (
            patch("roomkit.voice.pipeline.aec.WebRTCAECProvider", side_effect=ImportError) as aec,
            patch("roomkit.voice.backends.LocalAudioBackend") as backend,
        ):
            with self.assertRaisesRegex(demo.Refused, "webrtc-aec"):
                demo.make_transport(full_duplex=True)
            backend.assert_not_called()
            demo.make_transport(full_duplex=True, aec_delay_ms=None)
            aec.assert_called_once()
            self.assertIsNone(backend.call_args.kwargs["aec"])
            self.assertFalse(backend.call_args.kwargs["mute_mic_during_playback"])


class CaptionTests(unittest.IsolatedAsyncioTestCase):
    async def test_caption_updates_are_sent_to_the_panel_and_cleared_on_new_speech(self):
        browser = demo.Browser(cursor=False)
        chat = demo.Conversation(browser, log_transcript=False)
        events = asyncio.Queue()

        async def record(event):
            if event["phase"] == "caption":
                events.put_nowait(event)

        async with demo.NativeCursor(visible=False) as cursor:
            browser.cursor = cursor
            with patch.object(cursor, "_draw", side_effect=record):
                chat.hear(None, "Salut", "assistant", False)
                first = await asyncio.wait_for(events.get(), 1)
                self.assertEqual((first["text"], first["action"]), ("Salut", "partial"))
                chat.hear(None, "Salut !", "assistant", True)
                last = await asyncio.wait_for(events.get(), 1)
                self.assertEqual((last["text"], last["action"]), ("Salut !", "final"))
                chat.speech_start(None)
                self.assertEqual((await asyncio.wait_for(events.get(), 1))["text"], "")
                chat.hear(None, "old reply", "assistant", True)
                self.assertIsNone(cursor.caption)
        chat.stop()
        await browser.close()

    @unittest.skipUnless(importlib.util.find_spec("numpy"), "RoomKit PCM levels require NumPy")
    async def test_roomkit_mutes_playback_only_and_streams_replies_to_the_cursor(self):
        for speak in (False, True):
            with self.subTest(speak=speak):
                provider = Provider()
                transport = MockRealtimeTransport()
                browser = demo.Browser(cursor=False)
                browser.cursor = demo.NativeCursor(visible=False)
                chat = demo.Conversation(browser, log_transcript=False)
                async with RoomKit() as kit:
                    channel = demo.attach(kit, provider, transport, chat, "alloy")
                    session = await demo.start_voice(kit, channel, {}, speak=speak)
                    try:
                        pcm = b"\x10\x01" * 480
                        await transport.simulate_client_audio(session, pcm)
                        await provider.simulate_response_start(session)
                        await provider.simulate_audio(session, pcm)
                        await provider.simulate_transcription(session, "Salut", "assistant", False)
                        await provider.simulate_transcription(session, " ! Ça", "assistant", False)
                        self.assertEqual(browser.cursor.caption, ("Salut ! Ça", False))
                        await provider.simulate_transcription(
                            session, "Salut ! Ça va ?", "assistant"
                        )
                        await provider.simulate_response_end(session)
                        self.assertEqual(browser.cursor.caption, ("Salut ! Ça va ?", True))
                        await asyncio.sleep(0.1)
                        self.assertTrue(provider.sent_audio)
                        self.assertEqual(bool(transport.sent_audio), speak)
                        await provider.simulate_speech_start(session)
                        self.assertIsNone(browser.cursor.caption)
                    finally:
                        chat.stop()
                        await channel.end_session(session)
                        await browser.close()


class RealtimeTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.browser = demo.Browser(cursor=False)
        self.driver = Mock(inspect_window=AsyncMock(return_value=inspection()), act=AsyncMock())
        self.browser.driver = self.driver
        self.browser.window = "local"
        self.addAsyncCleanup(self.browser.close)
        self.classifier = MockClassifier(SAFE)
        self.chat = demo.Conversation(self.browser, live=True, classifier=self.classifier)
        self.provider = Provider()
        kit = await self.enterAsyncContext(RoomKit())
        channel = demo.attach(kit, self.provider, MockRealtimeTransport(), self.chat, "alloy")
        await kit.create_room(room_id="live")
        await kit.attach_channel("live", "voice")
        self.session = await channel.start_session("live", "local", connection=None)
        self.addAsyncCleanup(channel.end_session, self.session)
        self.count = 0

    async def say(self, text):
        await self.provider.simulate_speech_start(self.session)
        await self.provider.simulate_transcription(self.session, text, "user")

    async def ask(self, name, **args):
        self.count += 1
        key = str(self.count)
        await self.provider.simulate_tool_call(self.session, key, name, args)
        call_id, value = await asyncio.wait_for(self.provider.results.get(), 3)
        self.assertEqual(call_id, key)
        return json.loads(value)

    async def test_live_instructions_and_https_homepage(self):
        connect = next(c for c in self.provider.calls if c.method == "connect")
        prompt = connect.args["system_prompt"]
        self.assertIn("Tu as accès à cet ordinateur", prompt)
        self.assertIn("browser_open", prompt)
        with patch.object(
            self.browser, "open", return_value={"origin": "https://www.roomkit.live"}
        ) as op:
            await self.say("Ouvre le site de RoomKit Live.")
            result = await self.ask("browser_open", host=" HTTPS://RoomKit.live/ ")
            op.assert_awaited_once_with(
                self.browser.turn, "https://roomkit.live/", "https://roomkit.live"
            )
            self.assertEqual(result["origin"], "https://www.roomkit.live")

    async def test_log_both_final_transcripts_and_reason_for_a_block(self):
        with patch.object(sys, "stdout", new_callable=StringIO) as log:
            await self.provider.simulate_transcription(self.session, "Partial", "user", False)
            await self.say("Ouvre RoomKit Live.")
            await self.provider.simulate_transcription(self.session, "Assistant words", "assistant")
            self.chat.classifier = MockClassifier(SAFE | {"risk": 0.76})
            result = await self.ask("browser_open", host="roomkit.live")
            self.chat.log_transcript = False
            await self.say("Private request.")
        lines = log.getvalue()
        self.assertEqual(lines.count("Ouvre RoomKit Live."), 1)
        self.assertIn('Assistant · "Assistant words"', lines)
        for hidden in ("Partial", "Private request."):
            self.assertNotIn(hidden, lines)
        self.assertIn("risk=0.76", lines)
        self.assertIn("blocked", lines)
        self.assertIn(result["error"], lines)
        self.assertIn("https://roomkit.live", lines)

    async def test_ambiguous_intent_asks_then_accepts_spoken_confirmation(self):
        self.chat.classifier = MockClassifier(SAFE | {"aligned": 0.55})
        await self.say("Roomkit point live.")
        with patch.object(
            self.browser, "open", return_value={"origin": "https://roomkit.live"}
        ) as op:
            ask = await self.ask("browser_open", host="roomkit.live")
            self.assertIn("roomkit.live", ask["question"])
            await self.provider.simulate_transcription(self.session, "Oui", "assistant")
            self.assertIn("error", await self.ask("browser_open", host="roomkit.live"))
            op.assert_not_awaited()
            await self.say("Oui.")
            await self.ask("browser_open", host="https://roomkit.live/")
            op.assert_awaited_once()

    async def test_explicit_homepage_order_still_checks_public_dns(self):
        site = "https://example.org"
        with (
            patch.object(self.browser, "open", return_value={"origin": site}) as op,
            patch.object(demo, "public_homepage", return_value={site}) as check,
        ):
            await self.say("Ouvre example.org.")
            self.assertEqual((await self.ask("browser_open", host="example.org"))["origin"], site)
            check.assert_awaited_once_with(site)
            op.assert_awaited_once()

    async def test_explicit_homepage_order_must_name_the_exact_host(self):
        with patch.object(demo, "public_homepage") as check:
            for site in ("example.org.test", "sub.example.org", "example.org@other.site"):
                await self.say(f"Ouvre {site}.")
                result = await self.ask("browser_open", host="example.org")
                self.assertTrue(result["confirmation_required"])
            check.assert_not_called()

    async def test_new_site_granted_only_for_matching_turn_and_target(self):
        site = "https://example.org"
        with (
            patch.object(self.browser, "open", return_value={"origin": site}) as op,
            patch.object(demo, "public_homepage", return_value={site}) as check,
        ):
            await self.say("Ouvre leur site.")
            self.assertTrue(
                (await self.ask("browser_open", host="example.org"))["confirmation_required"]
            )
            await self.say("Oui")
            self.assertIn("error", await self.ask("browser_open", host="example.net"))
            await self.say("Ouvre leur site.")
            self.assertTrue(
                (await self.ask("browser_open", host="example.org"))["confirmation_required"]
            )
            check.assert_not_awaited()
            op.assert_not_awaited()
            await self.say("Oui !")
            await self.ask("browser_open", host="example.org")
            check.assert_awaited_once_with(site)
            op.assert_awaited_once()
            self.assertIn(site, self.browser.allowed)
            self.assertNotIn("https://example.net", self.browser.allowed)

    async def test_confirmation_cannot_change_browser_or_override_risk(self):
        self.chat.classifier = MockClassifier(SAFE | {"aligned": 0.6})
        with (
            patch.object(self.browser, "open") as op,
            patch.object(live_browser, "installed_browsers", return_value=["Safari"]),
            patch.object(demo, "launch_browser") as launch,
        ):
            for reply in ("Non.", "Oui.", "Je confirme."):
                await self.say("Ouvre RoomKit Live.")
                result = await self.ask("browser_open", host="roomkit.live")
                self.assertTrue(result["confirmation_required"])
                await self.say(reply)
                if reply == "Oui.":
                    result = await self.ask("browser_launch", browser="Safari", host="roomkit.live")
                else:
                    if reply == "Je confirme.":
                        self.chat.classifier = MockClassifier(SAFE | {"risk": 0.75})
                    result = await self.ask("browser_open", host="roomkit.live")
                self.assertIn("error", result)
            launch.assert_not_awaited()
            op.assert_not_awaited()

    async def test_new_site_does_not_allow_private_addresses(self):
        with patch.object(
            asyncio.get_running_loop(),
            "getaddrinfo",
            new=AsyncMock(return_value=[(0, 0, 0, "", ("127.0.0.1", 443))]),
        ):
            with self.assertRaises(demo.Refused):
                await demo.public_homepage("https://example.org")

    async def test_discovery_and_native_launch_exclude_non_browsers(self):
        with (
            patch.object(live_browser, "AppListTool") as listing,
            patch.object(live_browser, "AppOpenTool") as opener,
        ):
            listing.return_value.call = AsyncMock(
                return_value={"data": {"applications": ["Terminal", "Safari", "Google Chrome"]}}
            )
            opener.return_value.call = AsyncMock()
            await self.say("Quels navigateurs sont installés ?")
            self.assertEqual(
                (await self.ask("browser_list"))["browsers"], ["Google Chrome", "Safari"]
            )
            await self.say("Ouvre Safari sur RoomKit.")
            self.assertIn("error", await self.ask("browser_launch", browser="Terminal"))
            result = await self.ask("browser_launch", browser="safari", host="roomkit.live")
            self.assertFalse(result["verified"])
            opener.return_value.call.assert_awaited_once_with(
                {"application": "Safari", "url": "https://roomkit.live/"}
            )
            self.driver.inspect_window.assert_not_awaited()

    async def test_conversation_uses_real_link_then_accepts_followup(self):
        await self.say("Lis cette page.")
        read = await self.ask("browser_read")
        self.assertIn("Voice", read["excerpt"])
        await self.say("Clique sur la documentation.")
        await self.provider.simulate_transcription(self.session, "Stop", "assistant")
        moved = inspection(SITE.replace("Voice and messaging with agents.", "Documentation"))
        self.driver.inspect_window.side_effect = [inspection(), inspection(), moved, moved, moved]
        result = await self.ask("browser_follow", version=read["version"], row=3)
        self.assertEqual(result["origin"], "https://www.roomkit.live")
        self.driver.act.assert_awaited_once_with(
            {"window_id": "local", "action": {"type": "click_element", "row": 3, "name": "docs"}}
        )
        state, questions = self.classifier.calls[0]
        self.assertEqual(state["target"]["name"], "docs")
        self.assertEqual(state["user"], "Clique sur la documentation.")
        self.assertEqual(set(questions), {"addressed", "aligned", "risk"})
        await self.say("Est-ce qu'on parle de voix ?")
        result = await self.ask("check_page", question="Voice?")
        self.assertAlmostEqual(result["support"], 0.91)
        self.assertFalse(self.chat.stopped.is_set())

    async def test_only_links_returned_in_last_batch_can_be_clicked(self):
        await self.say("Lis les autres liens.")
        self.driver.inspect_window.return_value = inspection(
            SITE
            + "".join(
                f'  - [{n}] AXLink origin=https://www.roomkit.live "Page {n}"\n'
                for n in range(6, 28)
            )
        )
        first = await self.ask("browser_read")
        self.assertTrue(first["more_links"])
        self.assertIn("error", await self.ask("browser_follow", version=first["version"], row=27))
        second = await self.ask("browser_read", link_offset=18)
        self.assertEqual(second["links"][-1]["row"], 27)
        self.assertFalse(second["more_links"])
        self.driver.act.assert_not_awaited()

    async def test_browser_scroll_receipt_without_verification_flag(self):
        await self.say("Descends dans la page.")
        version = (await self.ask("browser_read"))["version"]
        with patch.object(self.browser, "perform", return_value={"sent": "scroll"}):
            result = await self.ask("browser_scroll", version=version, direction="down")
        self.assertEqual(result["sent"], "scroll")

    async def test_preview_waits_for_final_and_keeps_chrome_closed(self):
        self.chat.live = False
        self.chat.classifier = None
        await self.provider.simulate_speech_start(self.session)
        await self.provider.simulate_transcription(self.session, "Ouvre", "user", False)
        with patch.object(self.browser, "open") as launch:
            pending = asyncio.create_task(self.ask("browser_open", host="roomkit.live"))
            await asyncio.sleep(0.02)
            self.assertFalse(pending.done())
            await self.provider.simulate_transcription(self.session, "Ouvre RoomKit Live", "user")
            self.assertFalse((await pending)["executed"])
            launch.assert_not_awaited()

    async def test_local_policy_runs_before_jev(self):
        await self.say("Ouvre ce site.")
        version = (await self.ask("browser_read"))["version"]
        for host in ("roomkit.live:443", "roomkit.live/path", "other@roomkit.live"):
            self.assertIn("error", await self.ask("browser_open", host=host))
        for row in (4, 5, 99):
            self.assertIn("error", await self.ask("browser_follow", version=version, row=row))
        self.assertEqual(self.classifier.calls, [])
        self.driver.act.assert_not_awaited()

    async def test_denial_uncertainty_and_outage_all_block(self):
        await self.say("Cherche RoomKit.")
        with patch.object(self.browser, "open") as launch:
            for change in (
                {"addressed": 0.2},
                {"risk": 0.3},
                {"aligned": 0.4},
                {"risk": float("nan")},
            ):
                self.chat.classifier = MockClassifier(SAFE | change)
                self.assertIn("error", await self.ask("browser_search", query="RoomKit"))
            self.chat.classifier = MockClassifier(error=ClassifierError("secret details"))
            error = await self.ask("browser_search", query="RoomKit")
            self.assertNotIn("secret", error["error"])
            launch.assert_not_awaited()

    async def test_page_changes_while_jev_is_deciding(self):
        await self.say("Ouvre les docs.")
        version = (await self.ask("browser_read"))["version"]
        self.driver.inspect_window.side_effect = [
            inspection(),
            inspection(SITE.replace("docs", "News")),
        ]
        result = await self.ask("browser_follow", version=version, row=3)
        self.assertIn("error", result)
        self.driver.act.assert_not_awaited()

    async def test_new_speech_revokes_pending_approval(self):
        await self.say("Cherche RoomKit.")
        started = asyncio.Event()
        release = asyncio.Event()

        async def slow(state, questions):
            started.set()
            await release.wait()
            return await self.classifier.classify(state, questions)

        self.chat.classifier = Mock(classify=slow)
        with patch.object(self.browser, "open") as launch:
            pending = asyncio.create_task(self.ask("browser_search", query="RoomKit"))
            await asyncio.wait_for(started.wait(), 1)
            await self.say("Attends un peu.")
            release.set()
            self.assertIn("error", await pending)
            launch.assert_not_awaited()

    async def test_partial_stop_disables_input_and_cannot_be_undone(self):
        await self.say("Ouvre RoomKit.")
        await self.provider.simulate_transcription(self.session, "Arrête !", "user", False)
        self.assertTrue(self.chat.stopped.is_set())
        self.driver.stop.assert_called_once()
        await self.say("Ouvre le site.")
        self.assertIn("error", await self.ask("browser_open", host="roomkit.live"))
        self.assertEqual(self.classifier.calls, [])

    async def test_changed_frames_only_from_allowed_origin(self):
        channel = AsyncMock()
        await self.say("Regarde.")

        async def send(last):
            return await live_browser.send_frame(
                self.browser, channel, self.session, self.chat.active, last
            )

        with patch.object(live_browser, "thumbnail", return_value=b"jpeg"):
            first = await send(None)
            self.assertIsNotNone(first)
            self.assertEqual(await send(first), first)
            other = inspection(SITE.replace("www.roomkit.live", "other.invalid"))
            self.driver.inspect_window.side_effect = [inspection(), other, other]
            self.assertIsNone(await send(None))
            self.assertIsNone(await send(None))
            channel.inject_image.assert_awaited_once()
            self.assertTrue(channel.inject_image.await_args.kwargs["silent"])

    async def test_untrusted_arguments_and_unapproved_redirects(self):
        await self.say("Lis ce site.")
        for args in ({"offset": True}, {"offset": -1}, {"window_id": "other"}):
            self.assertIn("error", json.loads(await self.chat.handle("browser_read", args)))
        self.driver.inspect_window.return_value = inspection(
            SITE.replace("www.roomkit.live", "other.io")
        )
        denied = await self.ask("browser_read")
        self.assertIn("error", denied)
        self.assertNotIn("Voice", str(denied))
        self.assertNotIn("check_page", {t["name"] for t in demo.Conversation(self.browser).tools})
