"""Native desktop boundaries and an optional live macOS fixture."""

import asyncio
import base64
import os
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from uuid import uuid4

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
        for label in ("  ", "é" * 257):
            with self.assertRaises(InvalidInputError):
                await mouse.label_target(label)
        with self.assertRaises(UnsupportedResourceError):
            await mouse.perform("not-issued", True)
        with self.assertRaises(UnsupportedResourceError):
            await mouse.double_click("not-issued")
        with self.assertRaises(UnsupportedResourceError):
            await mouse.scroll("not-issued", 0, -4)
        for delta in [0, 101, -101]:
            with self.assertRaises(InvalidInputError):
                await mouse.scroll("not-issued", 0, delta)
        with self.assertRaises(TypeError):
            await mouse.perform("not-issued", 2)
        expected = InvalidInputError if sys.platform == "darwin" else UnsupportedResourceError
        with self.assertRaises(expected):
            await mouse.target(100, 30, 100, 75)
        self.assertEqual(mouse.cursor_events(), [])
        mouse.stop()
        with self.assertRaises(asyncio.CancelledError):
            await mouse.label_target("Details")
        with self.assertRaises(asyncio.CancelledError):
            await mouse.perform("not-issued", True)
        with self.assertRaises(asyncio.CancelledError):
            await mouse.double_click("not-issued")
        with self.assertRaises(asyncio.CancelledError):
            await mouse.scroll("not-issued", 0, 3)
        with self.assertRaises(asyncio.CancelledError):
            await mouse.dock_items()

    @unittest.skipUnless(
        sys.platform == "darwin" and os.getenv("ROOMKIT_TEST_CALCULATOR"),
        "requires Apple's Calculator in front in basic mode on the main display",
    )
    async def test_resolve_calculator_keypad_without_moving_the_pointer(self):
        driver = NativeDriver()
        windows = (await driver.list_windows({}))["data"]["windows"]
        app = os.environ["ROOMKIT_TEST_CALCULATOR"]
        if not windows or windows[0]["application"] != app:
            self.fail("Bring Calculator to the front and set its localized name.")
        await driver.inspect_window({"window_id": windows[0]["window_id"]})
        mouse = NativeMouse()
        self.addCleanup(mouse.stop)
        points = {}
        for key in ("4", "2", "+", "=", "−", "×", "÷", "%"):
            hit = await mouse.label_target(key)
            self.assertEqual(hit["application"], app)
            points[key] = hit["point"]
        self.assertEqual(len({tuple(p) for p in points.values()}), len(points))
        for key in ("4", "2", "+", "="):
            self.assertEqual((await mouse.label_target(key))["point"], points[key])
        with self.assertRaises(UnsupportedResourceError):
            await mouse.label_target("42+42=")

    @unittest.skipUnless(
        sys.platform == "darwin" and os.getenv("ROOMKIT_TEST_FINDER_ICONS"),
        "requires a test folder visible in Finder icon view",
    )
    async def test_finder_icons_without_opening_any_file(self):
        driver = NativeDriver()
        windows = (await driver.list_windows({}))["data"]["windows"]
        if (
            not windows
            or windows[0]["application"] != "Finder"
            or windows[0]["title"] != os.environ["ROOMKIT_TEST_FINDER_ICONS"]
        ):
            self.fail("Bring the Finder fixture to the front.")
        mouse = NativeMouse()
        self.addCleanup(mouse.stop)
        folder = await mouse.label_target("RBC")
        pdf = await mouse.label_target("2025FR.pdf")
        self.assertEqual(folder["application"], "Finder")
        self.assertNotEqual(folder["point"], pdf["point"])
        self.assertEqual(await mouse.label_target("2025FR"), pdf)
        with self.assertRaises(UnsupportedResourceError):
            await mouse.label_target("2025")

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


@unittest.skipUnless(
    sys.platform == "darwin" and os.environ.get("ROOMKIT_TEST_CHROME_INPUT") == "1",
    "requires foreground input in a temporary Chrome profile on macOS",
)
class NativeChromeInput(unittest.IsolatedAsyncioTestCase):
    async def test_page_receives_text_and_exactly_one_return(self):
        title = "RoomKit-" + uuid4().hex
        text = "Roomkit Live 🎵 café"
        root = Path(self.enterContext(tempfile.TemporaryDirectory(ignore_cleanup_errors=True)))
        page = root / "search.html"
        page.write_text(
            f"""<!doctype html><meta charset="utf-8"><title>{title}</title>
            <form><input autofocus aria-label="Search"></form>
            <a href="#guide"><span>Build Your First Agent</span></a>
            <a href="#hidden" style="position:absolute;top:5000px">Build Your First Agent</a>
            <button>Details</button><button>Details</button>
            <p><button id="target">{title}</button></p>
            <script>
              const target = document.getElementById('target');
              const clicks = [];
              target.onclick = e => clicks.push(e.detail);
              target.ondblclick = e =>
                document.title = 'Double ' + clicks.join(',') + '/' + e.detail;
              const field = document.querySelector('input');
              let submitted = 0;
              field.onbeforeinput = e => {{
                if (e.data === 'x' || e.data === 'Live') e.preventDefault()
              }};
              field.form.onsubmit = e => {{
                e.preventDefault();
                document.title = field.value === '{text}' ? 'Submitted ' + ++submitted : 'Wrong';
              }};
            </script>"""
        )
        process = await asyncio.create_subprocess_exec(
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "--user-data-dir=" + str(root / "profile"),
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
            "--disable-sync",
            "--disable-background-networking",
            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost",
            "--new-window",
            page.as_uri(),
            env={k: os.environ[k] for k in ("HOME", "PATH", "TMPDIR") if k in os.environ},
            stdout=asyncio.subprocess.DEVNULL,
            stderr=asyncio.subprocess.DEVNULL,
        )
        driver = NativeDriver()

        async def front():
            windows = (await driver.list_windows({}))["data"]["windows"]
            return windows[0] if windows else {}

        try:
            async with asyncio.timeout(12):
                while (window := await front()).get("title") != title:
                    self.assertIsNone(process.returncode)
                    await asyncio.sleep(0.1)
            self.assertEqual(window["application"], "Google Chrome")
            target = {"window_id": window["window_id"]}
            driver.enable_control(target["window_id"])
            await asyncio.sleep(0.6)

            # Resolve before any inspect_window call can warm up Chromium.
            mouse = NativeMouse()
            self.addCleanup(mouse.stop)
            link = await mouse.label_target("build  your first Agent")
            self.assertEqual(link["application"], "Google Chrome")
            self.assertEqual(len(link["point"]), 2)
            with self.assertRaisesRegex(UnsupportedResourceError, "Multiple visible controls"):
                await mouse.label_target("Details")
            with self.assertRaisesRegex(UnsupportedResourceError, "No visible control"):
                await mouse.label_target("No such link")

            async def send(kind, **args):
                self.assertEqual((await front())["window_id"], target["window_id"])
                await driver.inspect_window(target)
                return (
                    await driver.act(
                        {**target, "action": {"type": kind, **args}, "delivery_mode": "foreground"}
                    )
                )["data"]["effect"]

            self.assertEqual(await send("type_text", text="x"), "text_unconfirmed")
            self.assertEqual(await send("type_text", text=text), "text_observed")
            # A rejected insert must not be confirmed by a pre-existing substring.
            self.assertEqual(await send("type_text", text="Live"), "text_unconfirmed")
            await send("press_key", key="enter")
            await asyncio.sleep(0.5)
            self.assertEqual((await front())["title"], "Submitted 1")

            # Only the unique button in this fixture may receive physical input.
            button = await mouse.label_target(title)
            self.assertEqual((await front())["window_id"], target["window_id"])
            self.assertEqual(button["application"], "Google Chrome")
            receipt = await mouse.double_click(button["target_id"])
            self.assertEqual(receipt["sent"], "mouse_double_click")
            async with asyncio.timeout(3):
                while (current := await front()).get("title") != "Double 1,2/2":
                    self.assertEqual(current.get("window_id"), target["window_id"])
                    await asyncio.sleep(0.05)

            # Exercise the omnibox after switching and closing tabs. The
            # destination is our own file, even when Chrome shows suggestions.
            async def wait_for_title(expected):
                async with asyncio.timeout(5):
                    while True:
                        current = await front()
                        self.assertEqual(current.get("window_id"), target["window_id"])
                        if current["title"] == expected:
                            return
                        await asyncio.sleep(0.05)

            async def new_tab():
                previous = (await front())["title"]
                await send("press_key", key="t", modifiers=["cmd"])
                async with asyncio.timeout(5):
                    while (current := await front()).get("title") == previous:
                        self.assertEqual(current["window_id"], target["window_id"])
                        await asyncio.sleep(0.05)
                await asyncio.sleep(0.4)
                # Type into the newly focused address bar before any refocus.
                # Replace the selection with a local file before submitting.
                self.assertEqual(await send("type_text", text="sample.test"), "text_observed")
                await send("press_key", key="l", modifiers=["cmd"])
                self.assertEqual(await send("type_text", text=page.as_uri()), "text_observed")
                await send("press_key", key="enter")
                await wait_for_title(title)

            await new_tab()
            await send("press_key", key="1", modifiers=["cmd"])
            await wait_for_title("Double 1,2/2")
            await send("press_key", key="9", modifiers=["cmd"])
            await wait_for_title(title)
            await send("press_key", key="w", modifiers=["cmd"])
            await wait_for_title("Double 1,2/2")
            await new_tab()
        finally:
            driver.stop()
            if process.returncode is None:
                process.terminate()
            await process.wait()
