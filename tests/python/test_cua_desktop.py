"""Host-only display control over a real MCP pipe with a deterministic peer."""

import asyncio
import json
import sys
import tempfile
import unittest
from pathlib import Path

from process_helpers import assert_stopped
from roomkit_tools import CuaDriver, InvalidInputError, UnsupportedResourceError

PEER = """
import json, os, sys
from pathlib import Path

mode = sys.argv[1]
first = ("iVBORw0KGgoAAAANSUhEUgAAACAAAAAYCAIAAAAUMWhjAAA"
                  "AGElEQVR4nO3BAQ0AAADCoPdP7ewBFAAANwkYAAHw0wEXAAAAAElFTkS"
                  "uQmCC")
second = ("iVBORw0KGgoAAAANSUhEUgAAACAAAAAYCAIAAAAUMWhjAAA"
                  "AIklEQVR4nGP4T2PAMGrBqAWjFoxaMGrBqAWjFoxaMDQsAACAo/d5ePa"
                  "f+gAAAABJRU5ErkJggg==")
reads = 0
for line in sys.stdin:
    req = json.loads(line)
    if "id" not in req:
        continue
    if req["method"] == "initialize":
        out = {"protocolVersion":"2025-06-18", "capabilities":{"tools":{}},
               "serverInfo":{"name":"screen","version":"1"}}
    else:
        assert req["method"] == "tools/call"
        params = req["params"]
        name, args = params["name"], params["arguments"]
        if name == "get_desktop_state":
            assert args == {}
            reads += 1
            if mode == "wait" and reads == 2:
                Path(sys.argv[2]).write_text(str(os.getpid()))
                sys.stdin.read()
                break
            image = second if mode == "pixels" and reads == 2 else first
            bounds = {"x":2,"y":1,"width":10,"height":6}
            window = {"pid":12,"window_id":34,"title":"unrelated", "bounds":bounds}
            if mode == "replaced" and reads == 2:
                window["pid"] = 99
            meta = {"display":"primary","screenshot_width":32,"screenshot_height":24,
                    "screen_width":16,"screen_height":12,"scale_factor":2.0,
                    "windows":[window], "capture_id": str(reads)}
            if mode == "wrong_size":
                meta["screenshot_width"] = 33
            if mode == "wrong_display":
                meta["display"] = "other"
            if mode == "scale" and reads == 2:
                meta["scale_factor"] = 1.0
            if mode == "legacy":
                del meta["windows"]
            out = {"structuredContent":meta,
                   "content":[{"type":"image","mimeType":"image/png","data":image}]}
        elif name == "press_key":
            assert args["window_id"] == 34 and args["pid"] == 12
            out = {"structuredContent":{"effect":"sent"},"content":[]}
        else:
            assert mode in ("ok", "legacy")
            assert reads >= 2
            assert args.pop("target") == {"kind":"desktop","display_id":"primary"}
            if args.pop("delivery_mode", None) != "foreground":
                out = {"isError":True,"structuredContent":{"code":"background_unavailable"},
                       "content":[{"type":"text","text":"The app at this point is not in front."}]}
                print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":out}), flush=True)
                continue
            result = json.dumps([name, args])
            out = {"structuredContent":{"effect":"sent","summary":result},"content":[]}
    print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":out}), flush=True)
"""


def driver(mode: str = "ok", *args: str) -> CuaDriver:
    return CuaDriver(sys.executable, ["-c", PEER, mode, *args])


class CuaDesktop(unittest.IsolatedAsyncioTestCase):
    async def test_single_use_primary_display_and_explicit_gestures(self) -> None:
        cua = driver()
        self.addAsyncCleanup(cua.close_desktop)
        pos = {"x": 31, "y": 23}
        drag = {"from_x": 31, "from_y": 0, "to_x": 1, "to_y": 23}
        for action, name, args in (
            ({"type": "move_cursor", **pos}, "hover", pos),
            ({"type": "click", **pos}, "click", pos),
            ({"type": "right_click", **pos}, "click", {**pos, "button": "right"}),
            ({"type": "double_click", **pos}, "click", {**pos, "count": 2}),
            ({"type": "drag", **drag}, "drag", drag),
            (
                {"type": "scroll", **pos, "delta_x": -50, "delta_y": 0},
                "scroll",
                {**pos, "by": "line", "direction": "right", "amount": 50},
            ),
        ):
            frame = await cua.capture_desktop()
            self.assertEqual(frame["screenshot"]["mime_type"], "image/png")
            self.assertEqual(frame["screen_width"], 16)
            self.assertEqual(frame["screenshot_width"], 32)
            self.assertEqual(frame["windows"][0]["window_id"], "12:34")
            self.assertNotIn("title", frame["windows"][0])
            result = await cua.act_desktop(frame["sequence"], action)
            self.assertEqual(json.loads(result["message"]), [name, args])
            with self.assertRaisesRegex(InvalidInputError, "expired"):
                await cua.act_desktop(frame["sequence"], action)

    async def test_changed_frame_and_invalid_metadata_fail_closed(self) -> None:
        for mode in ("wrong_display", "wrong_size"):
            with self.assertRaises(UnsupportedResourceError):
                await driver(mode).capture_desktop()
        for mode in ("pixels", "scale", "replaced"):
            cua = driver(mode)
            frame = await cua.capture_desktop()
            with self.assertRaisesRegex(InvalidInputError, "changed"):
                await cua.act_desktop(frame["sequence"], {"type": "click", "x": 0, "y": 0})

    async def test_stale_or_unscoped_requests_cannot_send_input(self) -> None:
        cua = driver("legacy")
        first = await cua.capture_desktop()
        self.assertIsNone(first["windows"])
        current = (await cua.capture_desktop())["sequence"]
        click = {"type": "click", "x": 1, "y": 1}
        with self.assertRaises(InvalidInputError):
            await cua.act_desktop(first["sequence"], click)
        for action in (
            {**click, "x": 32},
            {**click, "y": 24},
            {**click, "scope": "desktop"},
            {"type": "press_key", "key": "enter"},
            {"type": "move_cursor", "x": 1, "y": 1, "pid": 4},
        ):
            with self.assertRaises(InvalidInputError):
                await cua.act_desktop(current, action)
        await cua.act({"window_id": "12:34", "action": {"type": "press_key", "key": "a"}})
        with self.assertRaises(InvalidInputError):
            await cua.act_desktop(current, click)
        last = await cua.capture_desktop()
        await cua.close_desktop()
        with self.assertRaises(InvalidInputError):
            await cua.act_desktop(last["sequence"], click)

    async def test_cancelled_preflight_releases_session_and_invalidates_frame(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            ready = Path(directory) / "reading"
            cua = driver("wait", str(ready))
            self.addAsyncCleanup(cua.close_desktop)
            sequence = (await cua.capture_desktop())["sequence"]
            click = {"type": "click", "x": 0, "y": 0}
            task = asyncio.create_task(cua.act_desktop(sequence, click))
            async with asyncio.timeout(5):
                while True:
                    try:
                        pid = int(await asyncio.to_thread(ready.read_text))
                        break
                    except (FileNotFoundError, ValueError):
                        await asyncio.sleep(0.005)
                task.cancel()
                with self.assertRaises(asyncio.CancelledError):
                    await task
                if sys.platform == "linux":
                    await assert_stopped([pid])
                with self.assertRaises(InvalidInputError):
                    await cua.act_desktop(sequence, click)
                self.assertNotEqual((await cua.capture_desktop())["sequence"], sequence)
