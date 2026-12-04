"""The RoomKit adapters deliver pixels only when the caller asks for them."""

import sys
import unittest

from roomkit.core.exceptions import UnservedToolCallError
from roomkit.providers.ai import AIImagePart, AITextPart
from roomkit_tools import (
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
