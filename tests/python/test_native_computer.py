"""Native desktop boundaries and an optional live macOS fixture."""

import asyncio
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
    NativeMouse,
    UnsupportedResourceError,
)


class NativeObservation(unittest.IsolatedAsyncioTestCase):
    async def test_physical_pointer_is_separate_and_stop_is_permanent(self):
        mouse = NativeMouse()
        self.assertEqual(mouse.cursor_events(), [])
        with self.assertRaises(UnsupportedResourceError):
            await mouse.perform("not-issued", True)
        expected = InvalidInputError if sys.platform == "darwin" else UnsupportedResourceError
        with self.assertRaises(expected):
            await mouse.target(100, 30, 100, 75)
        self.assertEqual(mouse.cursor_events(), [])
        mouse.stop()
        with self.assertRaises(asyncio.CancelledError):
            await mouse.perform("not-issued", True)
        with self.assertRaises(asyncio.CancelledError):
            await mouse.dock_items()

    async def test_read_only_and_no_implicit_discovery(self):
        driver = NativeDriver()
        self.assertEqual(driver.is_available(), sys.platform == "darwin")
        self.assertEqual(driver.cursor_events(), [])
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

    async def test_only_a_local_handle_can_be_bound_and_stop_is_permanent(self):
        driver = NativeDriver()
        with self.assertRaises(UnsupportedResourceError):
            driver.enable_control("native-not-issued")
        tool = ComputerActTool(driver)
        driver.stop()
        driver.stop()
        with self.assertRaises(asyncio.CancelledError):
            await tool.call(
                {
                    "window_id": "native-not-issued",
                    "action": {"type": "scroll", "x": 0, "y": 0, "delta_x": 0, "delta_y": -1},
                }
            )
        with self.assertRaises(UnsupportedResourceError):
            await driver.inspect_window({"window_id": "native-not-issued"})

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
