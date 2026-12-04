"""Both desktop tools over a real stdio exchange with a deterministic Cua peer."""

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
)

# An MCP server that rejects every unexpected method, tool and target.
PEER = """
import json, sys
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
            data = {"effect":"unverifiable","summary":"Input sent."}
        else:
            assert params["name"] == "get_window_state"
            assert args["pid"] == 12 and args["window_id"] == 34
            assert args["include_accessibility_tree"] is True or args["include_screenshot"] is True
            if args["include_screenshot"]:
                content = [{"type": "image", "mimeType": "image/png", "data":
                  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"}]
            observed = True
            data = {"pid":12, "window_id":34, "tree_markdown":"selected: Notes"}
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
