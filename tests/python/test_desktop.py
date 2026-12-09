"""The desktop assistance tools over deterministic stand-ins for the system's helper programs.

Each stand-in is put first on PATH and records its arguments; the local desktop
runs the macOS programs on macOS and the X11 or Wayland ones on Linux.
"""

import asyncio
import json
import os
import struct
import sys
import tempfile
import unittest
import zlib
from pathlib import Path
from unittest.mock import patch

from roomkit_tools import (
    AccessRefusedError,
    AppListTool,
    AppOpenTool,
    ClipboardPasteTool,
    ClipboardReadTool,
    ClipboardWriteTool,
    DesktopBackend,
    InvalidInputError,
    LimitExceededError,
    LocalDesktop,
    ScreenCaptureTool,
    UnsupportedResourceError,
)

MACOS = sys.platform == "darwin"

# One script serves every helper name; it acts on the name it was started as.
HELPER = r"""
import json, os, sys, time
name = os.path.basename(sys.argv[0])
args = sys.argv[1:]
state = os.environ["DESKTOP_FAKE"]
clipboard = os.path.join(state, "clipboard")
with open(os.path.join(state, "log"), "a", encoding="utf-8") as log:
    log.write(json.dumps([name, args]) + "\n")
if os.environ.get("DESKTOP_FAKE_SLEEP"):
    time.sleep(float(os.environ["DESKTOP_FAKE_SLEEP"]))
def refuse(message):
    sys.stderr.write(message + "\n")
    sys.exit(1)
def capture(path):
    with open(os.path.join(state, "capture.png"), "rb") as source, open(path, "wb") as out:
        out.write(source.read())
def paste_clipboard():
    if not os.path.exists(clipboard):
        return False
    with open(clipboard, "rb") as source:
        sys.stdout.buffer.write(source.read())
    return True
def copy_clipboard():
    with open(os.path.join(state, "locale"), "w", encoding="utf-8") as out:
        out.write(os.environ.get("LC_ALL", ""))
    data = sys.stdin.buffer.read()
    with open(clipboard, "wb") as out:
        out.write(data)
refusal = os.environ.get("DESKTOP_FAKE_REFUSE", "")
if name == "pbcopy" or (name == "xclip" and "-in" in args) or name == "wl-copy":
    copy_clipboard()
elif name == "pbpaste":
    paste_clipboard()
elif name == "xclip":
    paste_clipboard() or refuse("Error: target UTF8_STRING not available")
elif name == "wl-paste":
    paste_clipboard() or refuse("Nothing is copied")
elif name == "osascript" and "-l" in args:
    print(os.environ.get("DESKTOP_FAKE_PROBE",
        '{"permitted": true, "window": {"id": 7, "application": "Notes", "title": "Draft"}}'))
elif name in ("osascript", "wtype") or (name == "xdotool" and args[0] == "key"):
    if refusal:
        refuse(refusal)
elif name == "xdotool" and args[0] == "getactivewindow":
    print(42)
elif name == "xdotool" and args[0] == "getwindowname":
    print("Draft")
elif name == "xprop":
    print('WM_CLASS(STRING) = "%s"' % os.environ.get("DESKTOP_FAKE_CLASS", 'notes", "Notes'))
elif name in ("screencapture", "maim", "grim"):
    capture(args[-1])
"""

HELPERS = [
    "pbcopy",
    "pbpaste",
    "osascript",
    "screencapture",
    "open",
    "xclip",
    "xdotool",
    "xprop",
    "maim",
    "wl-copy",
    "wl-paste",
    "wtype",
    "grim",
    "gtk-launch",
    "xdg-open",
]


def png(width: int, height: int) -> bytes:
    """A valid 8-bit RGB PNG of the given size."""
    rows = b"".join(
        b"\x00" + bytes(v for x in range(width) for v in (x % 256, y % 256, 90))
        for y in range(height)
    )

    def chunk(kind: bytes, body: bytes) -> bytes:
        crc = struct.pack(">I", zlib.crc32(kind + body) & 0xFFFFFFFF)
        return struct.pack(">I", len(body)) + kind + body + crc

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(rows))
        + chunk(b"IEND", b"")
    )


class Fakes:
    """Stand-in helpers first on PATH, their state, and the log of their calls."""

    def __init__(self, folder: Path) -> None:
        self.bin = folder / "bin"
        self.state = folder / "state"
        self.bin.mkdir()
        self.state.mkdir()
        script = self.bin / "helper.py"
        script.write_text(f"#!{sys.executable}\n{HELPER}", encoding="utf-8")
        script.chmod(0o755)
        for name in HELPERS:
            (self.bin / name).symlink_to(script)
        (self.state / "capture.png").write_bytes(png(300, 200))

    def env(self, **extra: str) -> dict[str, str]:
        values = {
            "PATH": f"{self.bin}{os.pathsep}{os.environ.get('PATH', '')}",
            "DESKTOP_FAKE": str(self.state),
            "DISPLAY": ":99",
        }
        values.update(extra)
        return values

    def calls(self, name: str) -> list[list[str]]:
        log = self.state / "log"
        if not log.exists():
            return []
        lines = [json.loads(line) for line in log.read_text(encoding="utf-8").splitlines()]
        return [args for called, args in lines if called == name]

    def clipboard(self) -> str:
        return (self.state / "clipboard").read_text(encoding="utf-8")


class LocalDesktopTest(unittest.IsolatedAsyncioTestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.fakes = Fakes(Path(folder.name))
        self.environ(self.fakes.env())
        os.environ.pop("WAYLAND_DISPLAY", None)

    def environ(self, values: dict[str, str]) -> None:
        patcher = patch.dict(os.environ, values)
        patcher.start()
        self.addCleanup(patcher.stop)

    def test_definitions_name_the_tools_and_their_arguments(self) -> None:
        tools = {
            ScreenCaptureTool: ("screen_capture", {"target"}),
            ClipboardReadTool: ("clipboard_read", set()),
            ClipboardWriteTool: ("clipboard_write", {"text"}),
            ClipboardPasteTool: ("clipboard_paste", {"text"}),
            AppListTool: ("app_list", set()),
            AppOpenTool: ("app_open", {"application", "url"}),
        }
        for tool, (name, properties) in tools.items():
            definition = tool.definition()
            self.assertEqual(definition["name"], name)
            self.assertEqual(set(definition["input_schema"].get("properties", {})), properties)

    async def test_the_clipboard_keeps_accents_and_reports_a_cut(self) -> None:
        desktop = LocalDesktop(max_text_bytes=10)
        empty = await ClipboardReadTool(desktop).call({})
        self.assertEqual(empty["data"], {"text": "", "truncated": False})
        self.assertEqual(empty["text"], "The clipboard holds no text.\n")
        written = await ClipboardWriteTool(desktop).call({"text": "déjà vu"})
        self.assertEqual(written["data"], {"chars": 7})
        self.assertEqual(self.fakes.clipboard(), "déjà vu")
        self.assertEqual((await ClipboardReadTool(desktop).call({}))["data"]["text"], "déjà vu")
        await ClipboardWriteTool(LocalDesktop()).call({"text": "éééééé"})
        cut = await ClipboardReadTool(desktop).call({})
        self.assertEqual(cut["data"], {"text": "ééééé", "truncated": True})
        self.assertTrue(cut["text"].endswith("[truncated=true]\n"))
        with self.assertRaises(LimitExceededError):
            await ClipboardWriteTool(desktop).call({"text": "x" * 11})
        with self.assertRaises(InvalidInputError):
            await ClipboardWriteTool(desktop).call({"text": ""})
        if MACOS:
            # pbcopy is given a UTF-8 locale, whatever the host's.
            locale = (self.fakes.state / "locale").read_text(encoding="utf-8")
            self.assertEqual(locale, "en_US.UTF-8")

    async def test_paste_presses_the_right_keys_and_keeps_the_text_on_refusal(self) -> None:
        desktop = LocalDesktop()
        pasted = await ClipboardPasteTool(desktop).call({"text": "Merci !"})
        self.assertEqual(self.fakes.clipboard(), "Merci !")
        if MACOS:
            self.assertEqual(pasted["data"], {"chars": 7, "keys": "cmd+v"})
            self.assertIn("keystroke", self.fakes.calls("osascript")[-1][-1])
            refusal = "osascript is not allowed to send keystrokes. (1002)"
            expected = AccessRefusedError
        else:
            self.assertEqual(pasted["data"], {"chars": 7, "keys": "ctrl+v"})
            self.assertEqual(self.fakes.calls("xdotool")[-1], ["key", "--clearmodifiers", "ctrl+v"])
            self.environ({"DESKTOP_FAKE_CLASS": 'kitty", "kitty'})
            terminal = await ClipboardPasteTool(desktop).call({"text": "ls"})
            self.assertEqual(terminal["data"]["keys"], "ctrl+shift+v")
            refusal = "Can't open display"
            expected = UnsupportedResourceError
        self.environ({"DESKTOP_FAKE_REFUSE": refusal})
        with self.assertRaises(expected) as raised:
            await ClipboardPasteTool(desktop).call({"text": "kept"})
        self.assertIn("The text is on the clipboard", str(raised.exception))
        self.assertEqual(self.fakes.clipboard(), "kept")

    async def test_capture_names_the_window_and_fits_the_edge(self) -> None:
        capture = await ScreenCaptureTool(LocalDesktop(max_edge=150)).call({})
        data = capture["data"]
        self.assertEqual(data["target"], "window")
        self.assertEqual((data["application"], data["title"]), ("Notes", "Draft"))
        self.assertEqual((data["original_width"], data["original_height"]), (300, 200))
        self.assertEqual((data["width"], data["height"]), (150, 100))
        self.assertTrue(data["resized"])
        self.assertEqual(data["image"]["mime_type"], "image/png")
        self.assertTrue(data["image"]["base64"].startswith("iVBOR"))
        self.assertEqual(
            capture["text"],
            'Captured the frontmost window of Notes ("Draft"), 150x100 pixels.\n'
            "[resized_from=300x200]\n",
        )
        screen = await ScreenCaptureTool(LocalDesktop()).call({"target": "screen"})
        self.assertEqual(screen["data"]["application"], None)
        self.assertFalse(screen["data"]["resized"])
        if MACOS:
            window, display = self.fakes.calls("screencapture")
            self.assertEqual(window[window.index("-l") + 1], "7")
            self.assertIn("-m", display)
            self.environ({"DESKTOP_FAKE_PROBE": '{"permitted": false}'})
            with self.assertRaises(AccessRefusedError) as raised:
                await ScreenCaptureTool(LocalDesktop()).call({})
            self.assertIn("Screen Recording", str(raised.exception))
        else:
            window, display = self.fakes.calls("maim")
            self.assertEqual(window[window.index("--window") + 1], "42")
            self.assertNotIn("--window", display)

    async def test_applications_are_listed_and_opened_by_name_or_url(self) -> None:
        desktop = LocalDesktop()
        url = "https://www.example.com/post"
        if MACOS:
            listed = (await AppListTool(desktop).call({}))["data"]
            self.assertIn("Finder", listed["applications"])
            opened = await AppOpenTool(desktop).call({"application": "finder", "url": url})
            self.assertEqual(opened["data"], {"application": "Finder", "url": url})
            self.assertEqual(
                self.fakes.calls("open")[-1],
                ["-a", "/System/Library/CoreServices/Finder.app", url],
            )
            await AppOpenTool(desktop).call({"url": url})
            self.assertEqual(self.fakes.calls("open")[-1], [url])
        else:
            data = Path(self.fakes.state) / "share"
            (data / "applications").mkdir(parents=True)
            (data / "applications" / "web-browser.desktop").write_text(
                "[Desktop Entry]\nType=Application\nName=Web Browser\n", encoding="utf-8"
            )
            (data / "applications" / "helper.desktop").write_text(
                "[Desktop Entry]\nType=Application\nName=Helper\nNoDisplay=true\n",
                encoding="utf-8",
            )
            self.environ({"XDG_DATA_HOME": str(data), "XDG_DATA_DIRS": str(data / "none")})
            listed = (await AppListTool(desktop).call({}))["data"]
            self.assertEqual(listed, {"applications": ["Web Browser"], "truncated": False})
            opened = await AppOpenTool(desktop).call({"application": "browser", "url": url})
            self.assertEqual(opened["data"], {"application": "Web Browser", "url": url})
            self.assertEqual(self.fakes.calls("gtk-launch")[-1], ["web-browser", url])
            await AppOpenTool(desktop).call({"url": url})
            self.assertEqual(self.fakes.calls("xdg-open")[-1], [url])
        for arguments in ({}, {"url": "file:///etc/passwd"}, {"application": "No Such App"}):
            with self.subTest(arguments), self.assertRaises(InvalidInputError):
                await AppOpenTool(desktop).call(arguments)

    async def test_a_missing_helper_is_named(self) -> None:
        empty = Path(self.fakes.state) / "empty"
        empty.mkdir()
        self.environ({"PATH": str(empty)})
        with self.assertRaises(UnsupportedResourceError) as raised:
            await ClipboardReadTool(LocalDesktop()).call({})
        self.assertIn("pbpaste" if MACOS else "xclip", str(raised.exception))

    async def test_the_deadline_and_cancellation_stop_a_helper(self) -> None:
        self.environ({"DESKTOP_FAKE_SLEEP": "5"})
        with self.assertRaises(LimitExceededError):
            await ClipboardReadTool(LocalDesktop(timeout_ms=200)).call({})
        task = asyncio.ensure_future(ClipboardReadTool(LocalDesktop()).call({}))
        await asyncio.sleep(0.2)
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await asyncio.wait_for(task, 2)

    @unittest.skipIf(MACOS, "Wayland is a Linux session")
    async def test_wayland_uses_wl_clipboard_and_refuses_the_window(self) -> None:
        self.environ({"WAYLAND_DISPLAY": "wayland-0"})
        await ClipboardWriteTool(LocalDesktop()).call({"text": "wayland"})
        self.assertEqual(self.fakes.calls("wl-copy")[-1], ["--type", "text/plain;charset=utf-8"])
        self.assertEqual(
            (await ClipboardReadTool(LocalDesktop()).call({}))["data"]["text"], "wayland"
        )
        with self.assertRaises(UnsupportedResourceError):
            await ScreenCaptureTool(LocalDesktop()).call({})
        screen = await ScreenCaptureTool(LocalDesktop()).call({"target": "screen"})
        self.assertEqual(screen["data"]["width"], 300)


class BackendTest(unittest.IsolatedAsyncioTestCase):
    async def test_a_backend_reports_each_action_it_lacks(self) -> None:
        backend = DesktopBackend()
        self.assertTrue(backend.is_available())
        with self.assertRaises(UnsupportedResourceError):
            await ClipboardReadTool(backend).call({})
        with self.assertRaises(InvalidInputError):
            await ClipboardPasteTool(backend).call({"text": ""})

    def test_limits_must_be_positive(self) -> None:
        with self.assertRaises(InvalidInputError):
            LocalDesktop(max_edge=0)


if __name__ == "__main__":
    unittest.main()
