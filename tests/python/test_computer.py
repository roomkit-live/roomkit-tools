"""Both desktop tools over a real stdio exchange with a deterministic Cua peer."""

import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from roomkit_tools import (
    ComputerActTool,
    ComputerInspectWindowTool,
    ComputerListWindowsTool,
    CuaDriver,
    InvalidInputError,
    UnsupportedResourceError,
)

# An MCP server that rejects every unexpected method, tool and target.
PEER = """
import json, os, sys
if sys.platform == "linux":
    assert os.environ["CUA_DRIVER_RS_DISABLE_A11Y_ADVERTISE"] == "1"
    if "session" in sys.argv:
        assert os.environ.get("CUA_DRIVER_RS_ENABLE_WAYLAND", "unset") == sys.argv[-1]
acted = False
for line in sys.stdin:
    req = json.loads(line)
    if "id" not in req:
        continue
    method = req["method"]
    if method == "initialize":
        out = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
               "serverInfo": {"name": "fixture", "version": "1"}}
    elif method == "tools/call":
        params = req["params"]
        args = params["arguments"]
        content = []
        if params["name"] == "list_windows":
            assert args == {"on_screen_only": True}
            window = {"pid": 12, "window_id": 34, "app_name": "Notes", "title": "Draft"}
            data = {"windows": [window]}
        elif "mode-fixture" in sys.argv and params["name"] != "get_window_state":
            assert (args["pid"], args["window_id"]) == (12, 34)
            if params["name"] == "bring_to_front":
                assert observed and args == {"pid":12,"window_id":34}
                data = {"window_id":34, "summary":"Brought window to front."}
            elif params["name"] == "set_window_frame":
                assert "delivery_mode" not in args
                data = {"summary":"Frame did not settle.", "hint":"Check with verify_state."}
            elif args["delivery_mode"] == "background":
                out = {"isError":True,"structuredContent":{"code":"background_unavailable"},
                       "content":[{"type":"text","text":"Use invoke_menu or the browser tools."}]}
                print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":out}), flush=True)
                continue
            else:
                assert args["delivery_mode"] == "foreground"
                assert params["name"] in ("click", "drag", "press_key", "scroll", "type_text")
                if params["name"] in ("click", "drag", "scroll"):
                    assert observed
                if params["name"] == "click" and "x" in args:
                    assert (args["x"], args["y"], args["capture_id"]) == (10, 20, "frame")
                if params["name"] == "scroll":
                    assert (args["x"], args["y"]) == (10, 20) and "capture_id" not in args
                    assert (args["direction"], args["amount"], args["by"]) == ("down", 3, "line")
                sent = [params["name"], args.get("button"), args.get("count")]
                data = {"summary":f"Input sent. {json.dumps(sent)}",
                        "hint":"Continue with run_steps."}
        elif params["name"] in ("press_key", "click"):
            assert args["window_id"] == 34 and args["pid"] == 12
            if params["name"] == "click" and "x" in args:
                assert args == {"pid":12,"window_id":34,"x":10,"y":20,"capture_id":"frame"}
                assert observed
            elif params["name"] == "click":
                assert args == {"pid":12,"window_id":34,"element_token":"s00000009:3"}
                assert observed
            else:
                assert args["key"] == "enter"
                assert not acted
                acted = True
            data = {"effect":"unverifiable","summary":"Input sent."}
        else:
            assert params["name"] == "get_window_state"
            assert args["pid"] == 12 and args["window_id"] == 34
            assert args["include_accessibility_tree"] is True or args["include_screenshot"] is True
            if args["include_screenshot"]:
                content = [{"type": "image", "mimeType": "image/png", "data":
                  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"}]
            if args["include_screenshot"] and "row-fixture" in sys.argv:
                content[0]["data"] = ("iVBORw0KGgoAAAANSUhEUgAAACAAAAAYCAIAAAAUMWhjAAA"
                  "AGElEQVR4nO3BAQ0AAADCoPdP7ewBFAAANwkYAAHw0wEXAAAAAElFTkS"
                  "uQmCC")
            if "after-input" in sys.argv or "window-closed" in sys.argv:
                assert acted
            if "window-closed" in sys.argv:
                sys.exit(0)
            observed = True
            data = {"pid":12, "window_id":34, "tree_markdown":"selected: Notes"}
            if "mismatch" in sys.argv:
                data["window_id"] = 35
            if "invalid-frame" in sys.argv:
                data.update(screenshot_frame_valid=False, screenshot_error={"code":"unavailable"})
            if "row-fixture" in sys.argv:
                data["capture_id"] = "frame"
                data.update(snapshot_id="s00000009", tree_markdown='- [3] button "Total"')
        out = {"structuredContent": data, "content": content}
    else:
        raise ValueError(method)
    print(json.dumps({"jsonrpc": "2.0", "id": req["id"], "result": out}), flush=True)
"""


class DesktopTools(unittest.IsolatedAsyncioTestCase):
    async def test_click_and_key_target_one_window_and_detect_a_changed_row(self) -> None:
        tool = ComputerActTool(CuaDriver(sys.executable, ["-c", PEER, "row-fixture"]))
        target = {"window_id": "12:34"}
        click = {"type": "click_element", "row": 3, "name": "Total"}
        receipt = await tool.call({**target, "action": click})
        self.assertEqual(receipt["data"]["effect"], "unverifiable")
        self.assertEqual(receipt["text"], "Input sent.")
        await tool.call({**target, "action": {"type": "click", "x": 10, "y": 20}})
        with self.assertRaises(InvalidInputError):
            await tool.call({**target, "action": {**click, "name": "Other"}})
        await tool.call({**target, "action": {"type": "press_key", "key": "enter"}})

    async def test_foreground_routes_and_model_recovery(self) -> None:
        tool = ComputerActTool(
            CuaDriver(sys.executable, ["-c", PEER, "row-fixture", "mode-fixture"])
        )
        target = {"window_id": "12:34"}
        key = {"type": "press_key", "key": "l", "modifiers": ["ctrl"]}
        point = {"x": 10, "y": 20}
        for action, sent in (
            (key, ["press_key", None, None]),
            ({"type": "type_text", "text": "roomkit.live"}, ["type_text", None, None]),
            ({"type": "click_element", "row": 3, "name": "Total"}, ["click", None, None]),
            ({"type": "click", **point}, ["click", None, None]),
            ({"type": "right_click", **point}, ["click", "right", None]),
            ({"type": "double_click", **point}, ["click", None, 2]),
            ({"type": "scroll", **point, "delta_x": 0, "delta_y": -3}, ["scroll", None, None]),
            (
                {"type": "drag", "from_x": 2, "from_y": 3, "to_x": 10, "to_y": 20},
                ["drag", None, None],
            ),
        ):
            result = await tool.call({**target, "delivery_mode": "foreground", "action": action})
            self.assertIn(json.dumps(sent), result["text"])
            self.assertIn("computer_inspect_window", result["text"])
            self.assertNotIn("run_steps", result["text"])
        with self.assertRaisesRegex(UnsupportedResourceError, "foreground alongside window_id"):
            await tool.call({**target, "delivery_mode": "background", "action": key})
        with self.assertRaises(InvalidInputError):
            await tool.call({**target, "delivery_mode": "other", "action": key})
        frame = {"type": "set_window_frame", "x": 0, "y": 0, "width": 200, "height": 100}
        with self.assertRaisesRegex(InvalidInputError, "Omit delivery_mode"):
            await tool.call({**target, "delivery_mode": "foreground", "action": frame})
        result = await tool.call({**target, "action": frame})
        self.assertIn("Frame did not settle.", result["text"])
        self.assertIn("computer_inspect_window", result["text"])
        self.assertNotIn("verify_state", result["text"])

    async def test_exact_focus_and_pointer_preflight(self):
        driver = CuaDriver(sys.executable, ["-c", PEER, "mode-fixture"])
        focus = {"window_id": "12:34", "action": {"type": "focus_window"}}
        result = await driver.act({**focus, "observe": "tree"})
        self.assertIn("Brought window to front.", result["text"])
        self.assertEqual(result["data"]["observation"]["window_id"], "12:34")
        with self.assertRaisesRegex(InvalidInputError, "Omit delivery_mode"):
            await driver.act({**focus, "delivery_mode": "foreground"})
        wrong = CuaDriver(sys.executable, ["-c", PEER, "mismatch"])
        invalid = CuaDriver(sys.executable, ["-c", PEER, "invalid-frame"])
        with self.assertRaisesRegex(UnsupportedResourceError, "different window"):
            await wrong.act(focus)
        for action in (
            {"type": "double_click", "x": 1, "y": 0},
            {"type": "right_click", "x": 0, "y": 1},
            {"type": "scroll", "x": 1, "y": 0, "delta_x": 1, "delta_y": 0},
        ):
            request = {"window_id": "12:34", "action": action}
            with self.assertRaisesRegex(InvalidInputError, "outside"):
                await driver.act(request)
            with self.assertRaisesRegex(UnsupportedResourceError, "different window"):
                await wrong.act(request)
            with self.assertRaisesRegex(UnsupportedResourceError, "verify the window"):
                await invalid.act(request)

    async def test_observation_reads_once_after_input_and_keeps_the_receipt_on_failure(self):
        target = {"window_id": "12:34", "action": {"type": "press_key", "key": "enter"}}
        tool = ComputerActTool(CuaDriver(sys.executable, ["-c", PEER, "after-input"]))
        plain = await tool.call(target)
        self.assertNotIn("observation", plain["data"])
        for mode in ("tree", "screenshot"):
            result = await tool.call({**target, "observe": mode})
            state = result["data"]["observation"]
            self.assertEqual(state["window_id"], target["window_id"])
            self.assertEqual(state["screenshot"] is not None, mode == "screenshot")
            self.assertIn("Input sent.", result["text"])
            self.assertIn("selected: Notes", result["text"])
        closed = ComputerActTool(CuaDriver(sys.executable, ["-c", PEER, "window-closed"]))
        result = await closed.call({**target, "observe": "tree"})
        self.assertNotIn("observation", result["data"])
        self.assertEqual(result["data"]["effect"], "unverifiable")
        self.assertIn("Follow-up observation failed", result["text"])

    @unittest.skipUnless(sys.platform == "linux", "Linux Cua session selection")
    async def test_native_wayland_is_enabled_only_in_the_child_and_respects_overrides(self):
        flag = "CUA_DRIVER_RS_ENABLE_WAYLAND"
        for session, setting, expected in (
            ("wayland", None, "1"),
            ("wayland", "0", "0"),
            ("x11", None, "unset"),
        ):
            with patch.dict(os.environ, XDG_SESSION_TYPE=session, WAYLAND_DISPLAY="wayland-test"):
                os.environ.pop(flag, None)
                if setting is not None:
                    os.environ[flag] = setting
                driver = CuaDriver(sys.executable, ["-c", PEER, "session", expected])
                await driver.list_windows({})
                self.assertEqual(os.environ.get(flag), setting)

    def test_discovery_finds_a_launcher_without_executing_it(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with patch.dict(os.environ, {"PATH": directory, "HOME": directory}):
                self.assertIsNone(CuaDriver.detect_local())
                launcher = root / ("cua-driver.exe" if os.name == "nt" else "cua-driver")
                launcher.write_text("not an executable program")
                launcher.chmod(0o700)
                driver = CuaDriver.detect_local()
                assert driver is not None
                self.assertTrue(driver.is_available())
                launcher.unlink()
                self.assertFalse(driver.is_available())

    async def test_windows_and_optional_image(self):
        driver = CuaDriver(sys.executable, ["-u", "-c", PEER])
        windows = await ComputerListWindowsTool(driver).call({})
        (window,) = windows["data"]["windows"]
        self.assertEqual(window["application"], "Notes")
        inspect = ComputerInspectWindowTool(driver)
        for capture in (False, True):
            arguments = {"window_id": window["window_id"]}
            if capture:
                arguments["include_screenshot"] = True
            result = await inspect.call(arguments)
            self.assertIn("selected: Notes", result["text"])
            self.assertEqual("1 x 1 pixels" in result["text"], capture)
            self.assertEqual(result["data"]["screenshot"] is not None, capture)
        grid = await inspect.call(
            {**arguments, "include_screenshot": True, "coordinate_grid": True}
        )
        self.assertIn("grid labels", grid["text"])
        self.assertNotEqual(grid["data"]["screenshot"], result["data"]["screenshot"])
        with self.assertRaisesRegex(InvalidInputError, "include_screenshot"):
            await inspect.call({"window_id": window["window_id"], "coordinate_grid": True})
        with self.assertRaises(InvalidInputError):
            await inspect.call({"window_id": window["window_id"], "pid": 42})
