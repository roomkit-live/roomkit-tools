"""Offline tests of the macOS example's decision loop, using the real RoomKit tool adapters."""

import argparse
import sys
import unittest
from unittest.mock import AsyncMock, patch

from example_paths import PYTHON_EXAMPLES
from roomkit_tools import ComputerBackend

EXAMPLES = PYTHON_EXAMPLES / "desktop/native"
with patch.object(sys, "path", [str(EXAMPLES), *sys.path]):
    import roomkit_voice_browser as demo

START = """- [1] AXWebArea "Browser"
  - [2] AXLink origin=https://www.google.com "Search Google"
"""
RESULTS = """- [1] AXWindow "Search"
  - [2] AXWebArea origin=https://www.google.com "Results"
    - [3] AXLink origin=https://roomkit.live.invalid "RoomKit Live"
    - [4] AXWebArea origin=https://www.roomkit.live "Embedded"
      - [5] AXLink origin=https://roomkit.live "RoomKit Live"
    - [6] AXLink origin=http://roomkit.live "RoomKit Live"
    - [7] AXLink origin=https://www.roomkit.live "RoomKit — Conversations"
  - [8] AXLink origin=https://www.roomkit.live "RoomKit browser UI"
"""
SITE = """- [1] AXWebArea origin=https://www.roomkit.live "RoomKit"
  - [2] AXStaticText "Voice, messaging and AI agents, in one framework."
"""


class Browser(ComputerBackend):
    def __init__(self):
        self.trace = []
        self.pages = iter([START, RESULTS, SITE, SITE])

    def enable_control(self, window_id):
        self.trace.append(window_id)

    def cursor_events(self):
        return []

    async def list_windows(self, arguments):
        raise AssertionError("The model cannot list other windows")

    async def inspect_window(self, arguments):
        if arguments != {"window_id": "sample"}:
            raise AssertionError("Unexpected inspection")
        self.trace.append("read")
        return {"text": next(self.pages), "data": {"screenshot": None}}

    async def act(self, arguments):
        self.trace.append((arguments["window_id"], arguments["action"]["row"]))
        return {"text": "sent", "data": {}}


class VoiceBrowserTests(unittest.IsolatedAsyncioTestCase):
    def test_intent_is_limited_to_a_positive_roomkit_live_request(self):
        self.assertTrue(demo.matches_request("Cherche Room Kit Live sur Google."))
        for text in ("Lis le site de ma banque", "Ne cherche pas RoomKit Live", "Stop"):
            self.assertFalse(demo.matches_request(text))

    def test_only_an_https_link_in_the_outer_page_can_be_selected(self):
        origin, links, _ = demo.page(RESULTS)
        self.assertEqual(origin, demo.GOOGLE)
        self.assertEqual(demo.result_link(links)["row"], 7)
        self.assertIsNone(demo.result_link(links[:-1]))
        self.assertIsNone(demo.page('- [1] AXWebArea "origin=https://www.roomkit.live"')[0])
        self.assertNotIn("Rust", demo.summary(["Voice and messaging framework"]))

    async def test_arrival_then_fresh_read_then_summary(self):
        driver = Browser()
        args = argparse.Namespace(direct=False, no_cursor=True, wait=2)
        narrator = AsyncMock()
        narrator.say.side_effect = driver.trace.append
        await demo.navigate(driver, "sample", "Cherche RoomKit Live", args, narrator)
        self.assertEqual(
            driver.trace[:6], ["sample", "read", ("sample", 2), "read", ("sample", 7), "read"]
        )
        self.assertIn("arrivé", driver.trace[6])
        self.assertEqual(driver.trace[7], "read")
        self.assertIn("messagerie", driver.trace[8])
        self.assertEqual(narrator.say.await_count, 2)

    async def test_redirect_does_not_trigger_arrival_or_success_overlay(self):
        driver = Browser()
        driver.pages = iter([SITE.replace("roomkit.live", "roomkit.live.invalid")] * 8)
        visit = demo.Visit("sample", direct=False)
        visit.stage = "site"
        narrator, cursor = AsyncMock(), AsyncMock()
        reader = demo.ReadPage(driver, visit, narrator, cursor, 1)
        with self.assertRaises(demo.ToolFailedError):
            await reader.handler("computer_inspect_window", {"window_id": "sample"})
        self.assertFalse(reader.arrived)
        narrator.say.assert_not_awaited()
        cursor.verified.assert_not_awaited()
