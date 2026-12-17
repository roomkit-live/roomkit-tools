"""Native observation boundaries and an optional live macOS fixture."""

import base64
import os
import struct
import sys
import unittest

from roomkit_tools import (
    ComputerActTool,
    ComputerInspectWindowTool,
    ComputerListWindowsTool,
    InvalidInputError,
    NativeDriver,
    UnsupportedResourceError,
)


class NativeObservation(unittest.IsolatedAsyncioTestCase):
    async def test_read_only_and_no_implicit_discovery(self):
        driver = NativeDriver()
        self.assertEqual(driver.is_available(), sys.platform == "darwin")
        inspect = ComputerInspectWindowTool(driver)
        with self.assertRaises(UnsupportedResourceError):
            await inspect.call({"window_id": "12:34"})
        with self.assertRaises(InvalidInputError):
            await inspect.call({"window_id": "12:34", "coordinate_grid": True})
        with self.assertRaises(UnsupportedResourceError):
            await ComputerActTool(driver).call(
                {"window_id": "12:34", "action": {"type": "press_key", "key": "2"}}
            )
        if not driver.is_available():
            with self.assertRaises(UnsupportedResourceError):
                await ComputerListWindowsTool(driver).call({})

    @unittest.skipUnless(
        sys.platform == "darwin" and os.getenv("ROOMKIT_NATIVE_TEST_TITLE"),
        "requires a dedicated test window and permission to capture it",
    )
    async def test_one_visible_window(self):
        driver = NativeDriver()
        result = await ComputerListWindowsTool(driver).call({})
        self.assertFalse(result["data"]["truncated"])
        (window,) = [
            row
            for row in result["data"]["windows"]
            if row["title"] == os.environ["ROOMKIT_NATIVE_TEST_TITLE"]
        ]
        target = {"window_id": window["window_id"]}
        with self.assertRaises(UnsupportedResourceError):
            await NativeDriver().inspect_window(target)
        inspect = ComputerInspectWindowTool(driver)
        read = await inspect.call(target)
        self.assertIsNone(read["data"]["screenshot"])
        self.assertIn(os.environ["ROOMKIT_NATIVE_TEST_TEXT"], read["data"]["accessibility_tree"])
        if secret := os.environ.get("ROOMKIT_NATIVE_TEST_EXCLUDED"):
            self.assertNotIn(secret, read["text"])
            self.assertNotIn(secret, read["data"]["accessibility_tree"])
        for grid in [False, True]:
            image = await inspect.call(
                {**target, "include_screenshot": True, "coordinate_grid": grid}
            )
            self.assertNotIn("iVBOR", image["text"])
            png = base64.b64decode(image["data"]["screenshot"]["base64"], validate=True)
            self.assertTrue(png.startswith(b"\x89PNG\r\n\x1a\n"))
            width, height = struct.unpack(">II", png[16:24])
            self.assertGreater(min(width, height), 0)
            if not grid:
                self.assertIn(f"{width} x {height}", image["text"])
