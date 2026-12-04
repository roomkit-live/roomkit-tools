"""Both desktop tools over a real stdio exchange with a deterministic Cua peer."""

import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from roomkit_tools import (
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
        else:
            assert params["name"] == "get_window_state"
            assert args["pid"] == 12 and args["window_id"] == 34
            assert args["include_accessibility_tree"] is True
            if args["include_screenshot"]:
                content = [{"type": "image", "mimeType": "image/png", "data":
                  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+kWQAAAABJRU5ErkJggg=="}]
            data = {"pid": 12, "window_id": 34, "tree_markdown": "selected: Notes"}
        out = {"structuredContent": data, "content": content}
    else:
        raise ValueError(method)
    print(json.dumps({"jsonrpc": "2.0", "id": req["id"], "result": out}), flush=True)
"""


class DesktopTools(unittest.IsolatedAsyncioTestCase):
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
            self.assertEqual(result["text"], "selected: Notes")
            self.assertEqual(result["data"]["screenshot"] is not None, capture)
        with self.assertRaises(InvalidInputError):
            await inspect.call({"window_id": window["window_id"], "pid": 42})
