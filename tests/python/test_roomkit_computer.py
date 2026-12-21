"""The RoomKit adapters deliver pixels only when the caller asks for them."""

import sys
import unittest

from roomkit.core.exceptions import UnservedToolCallError
from roomkit.providers.ai import AIImagePart, AITextPart
from roomkit_tools import (
    ComputerAct,
    ComputerActTool,
    ComputerInspectWindow,
    ComputerInspectWindowTool,
    ComputerListWindows,
    ComputerListWindowsTool,
    CuaDriver,
)
from test_computer import PEER


class DesktopAdapters(unittest.IsolatedAsyncioTestCase):
    async def test_selection_and_image_delivery(self):
        backend = CuaDriver(sys.executable, ["-u", "-c", PEER])
        listing = ComputerListWindows(ComputerListWindowsTool(backend))
        inspect = ComputerInspectWindow(ComputerInspectWindowTool(backend))
        self.assertIn("Draft", await listing.handler("computer_list_windows", {}))
        with self.assertRaises(UnservedToolCallError):
            await listing.handler("computer_inspect_window", {})
        arguments = {"window_id": "12:34"}
        self.assertEqual(
            await inspect.handler("computer_inspect_window", arguments), "selected: Notes"
        )
        text, image = await inspect.handler(
            "computer_inspect_window", {**arguments, "include_screenshot": True}
        )
        self.assertIsInstance(text, AITextPart)
        self.assertIn("1 x 1 pixels", text.text)
        self.assertIn("selected: Notes", text.text)
        self.assertIsInstance(image, AIImagePart)
        self.assertEqual(image.mime_type, "image/png")
        self.assertTrue(image.url.startswith("data:image/png;base64,iVBOR"))

    async def test_window_actions_keep_explicit_scope_and_delivery(self):
        driver = CuaDriver(sys.executable, ["-c", PEER, "mode-fixture", "row-fixture"])
        adapter = ComputerAct(ComputerActTool(driver))
        window = {"window_id": "12:34"}
        focus = await adapter.handler(
            "computer_act", {**window, "action": {"type": "focus_window"}}
        )
        self.assertIn("Brought window to front", focus)
        for action in (
            {"type": "double_click"},
            {"type": "right_click"},
            {"type": "scroll", "delta_x": 0, "delta_y": -3},
        ):
            request = {
                **window,
                "action": {**action, "x": 10, "y": 20},
                "delivery_mode": "foreground",
            }
            self.assertIn("Input sent", await adapter.handler("computer_act", request))

    async def test_act_returns_observed_pixels_as_an_image_part(self):
        backend = CuaDriver(sys.executable, ["-u", "-c", PEER, "after-input"])
        act = ComputerAct(ComputerActTool(backend))
        args = {"window_id": "12:34", "action": {"type": "press_key", "key": "enter"}}
        self.assertEqual(await act.handler("computer_act", args), "Input sent.")
        text, image = await act.handler("computer_act", {**args, "observe": "screenshot"})
        self.assertIn("selected: Notes", text.text)
        self.assertNotIn("iVBOR", text.text)
        self.assertIsInstance(image, AIImagePart)
        self.assertTrue(image.url.startswith("data:image/png;base64,iVBOR"))
