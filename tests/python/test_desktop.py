"""The desktop assistance tools over deterministic stand-ins for the system's helper programs.

Each stand-in is put alone on PATH and records its arguments; the local desktop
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
    ActiveWindowTool,
    AppListTool,
    AppOpenTool,
    AudioVolumeTool,
    CameraCaptureTool,
    CameraListTool,
    ClipboardPasteTool,
    ClipboardReadTool,
    ClipboardWriteTool,
    DesktopBackend,
    InvalidInputError,
    LimitExceededError,
    LocalDesktop,
    MediaControlTool,
    ScreenCaptureTool,
    SelectedTextTool,
    TimerCancelTool,
    TimerListTool,
    TimerStartTool,
    UnsupportedResourceError,
)

MACOS = sys.platform == "darwin"
WINDOWS = sys.platform == "win32"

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
def volume(level=None, muted=None):
    # The output's volume in percent and its mute, kept as "56 0".
    path = os.path.join(state, "volume")
    current = open(path).read().split() if os.path.exists(path) else ["56", "0"]
    if level is not None:
        current[0] = str(level)
    if muted is not None:
        current[1] = "1" if muted else "0"
    with open(path, "w") as out:
        out.write(" ".join(current))
    return int(current[0]), current[1] == "1"
refusal = os.environ.get("DESKTOP_FAKE_REFUSE", "")
selection = os.environ.get("DESKTOP_FAKE_SELECTION", "")
script = args[args.index("-e") + 1] if "-e" in args else ""
if name == "pbcopy" or (name == "xclip" and "-in" in args) or name == "wl-copy":
    copy_clipboard()
elif name == "pbpaste":
    paste_clipboard()
elif (name == "xclip" and "primary" in args) or (name == "wl-paste" and "--primary" in args):
    sys.stdout.write(selection) if selection else refuse("Nothing is selected")
elif name == "xclip":
    paste_clipboard() or refuse("Error: target UTF8_STRING not available")
elif name == "wl-paste":
    paste_clipboard() or refuse("Nothing is copied")
elif name == "osascript" and script.startswith("// probe"):
    print(os.environ.get("DESKTOP_FAKE_PROBE", '{"permitted": true, "window": '
        '{"id": 7, "pid": 99, "application": "Notes", "title": "Draft"}}'))
elif name == "osascript" and script.startswith("// front"):
    print(os.environ.get("DESKTOP_FAKE_FRONT",
        '{"window": {"id": 7, "pid": 99, "application": "Google Chrome", "title": null}}'))
elif name == "osascript" and script.startswith("// details"):
    print(json.dumps({"title": "Feed | LinkedIn" if args[-2] == "title" else None,
        "url": "https://www.linkedin.com/feed/" if args[-1] == "chromium" else None}))
elif name == "osascript" and script.startswith("// selection"):
    if refusal:
        refuse(refusal)
    way = os.environ.get("DESKTOP_FAKE_WAY", "selected") if selection else "none"
    print(way + "\n" + os.environ.get("DESKTOP_FAKE_APP", "Notes") + "\n" + selection)
elif name == "osascript" and script.startswith("// media"):
    print("refused" if refusal else "pressed")
elif name == "osascript" and script.startswith("-- volume"):
    level, muted = args[-2:]
    muted = {"": None, "true": True, "false": False}[muted]
    level, muted = volume(int(level) if level else None, muted)
    print(level, "true" if muted else "false")
elif name == "wpctl":
    if args[0] == "set-volume":
        volume(level=int(args[2].rstrip("%")))
    elif args[0] == "set-mute":
        volume(muted=args[2] == "1")
    else:
        level, muted = volume()
        print("Volume: %.2f%s" % (level / 100, " [MUTED]" if muted else ""))
elif name == "pactl":
    if args[0] == "set-sink-volume":
        volume(level=int(args[2].rstrip("%")))
    elif args[0] == "set-sink-mute":
        volume(muted=args[2] == "1")
    elif args[0] == "get-sink-volume":
        level, _ = volume()
        print("Volume: front-left: 1 / %3d%% / -1 dB,   front-right: 1 / %3d%% / -1 dB"
            % (level, level))
    else:
        # pactl translates the answer outside the C locale.
        english = os.environ.get("LC_ALL") == "C"
        yes, no = ("yes", "no") if english else ("oui", "non")
        print(("Mute: " if english else "Sourdine : ") + (yes if volume()[1] else no))
elif name == "shortcuts":
    if refusal:
        refuse(refusal)
    with open(args[args.index("--input-path") + 1], encoding="utf-8") as given:
        with open(os.path.join(state, "shortcut-input"), "w", encoding="utf-8") as out:
            out.write(given.read())
elif name == "playerctl":
    if os.environ.get("DESKTOP_FAKE_NO_PLAYER"):
        refuse("No players found")
elif name in ("osascript", "wtype") or (name == "xdotool" and args[0] == "key"):
    if refusal:
        refuse(refusal)
elif name == "xdotool" and args[0] == "getactivewindow":
    print(7 if os.environ.get("DESKTOP_FAKE_OWN") else 42)
elif name == "xdotool" and args[0] == "getwindowname":
    print("Draft")
elif name == "xprop" and args[:2] == ["-root", "_NET_CLIENT_LIST_STACKING"]:
    # Window 42 below the host's own, 7, which has the focus.
    print("_NET_CLIENT_LIST_STACKING(WINDOW): window id # 0x2a, 0x7")
elif name == "xprop" and "_NET_WM_PID" in args:
    # The host is this fake's parent: its own window is 7.
    own = os.environ.get("DESKTOP_FAKE_OWN") and args[1] == "7"
    print("_NET_WM_PID(CARDINAL) = %d" % (os.getppid() if own else 4242))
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
    "wpctl",
    "pactl",
    "playerctl",
    "shortcuts",
    "notify-send",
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
            # The stand-ins alone: a helper the test removes must be missing,
            # never the computer's own, which would act on its desktop.
            "PATH": str(self.bin),
            # No session bus either: the desktop portals are not reached.
            "DBUS_SESSION_BUS_ADDRESS": f"unix:path={self.state / 'no-bus'}",
            "DESKTOP_FAKE": str(self.state),
            "DISPLAY": ":99",
            # Not GNOME nor KDE, whatever desktop runs the tests.
            "XDG_CURRENT_DESKTOP": "",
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


@unittest.skipIf(WINDOWS, "The stand-ins are Unix scripts; Windows is driven through Win32")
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
            CameraListTool: ("camera_list", set()),
            CameraCaptureTool: ("camera_capture", {"camera"}),
            ClipboardReadTool: ("clipboard_read", set()),
            ClipboardWriteTool: ("clipboard_write", {"text"}),
            ClipboardPasteTool: ("clipboard_paste", {"text"}),
            ActiveWindowTool: ("active_window", set()),
            SelectedTextTool: ("selected_text", set()),
            AudioVolumeTool: ("audio_volume", {"level", "muted"}),
            MediaControlTool: ("media_control", {"action"}),
            TimerStartTool: ("timer_start", {"seconds", "label"}),
            TimerListTool: ("timer_list", set()),
            TimerCancelTool: ("timer_cancel", {"id"}),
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
            # The host's own window in front: the one below it is captured.
            self.environ({"DESKTOP_FAKE_OWN": "1"})
            await ScreenCaptureTool(LocalDesktop()).call({})
            below = self.fakes.calls("maim")[-1]
            self.assertEqual(below[below.index("--window") + 1], "42")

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

    async def test_the_window_in_front_is_named_with_its_page(self) -> None:
        desktop = LocalDesktop()
        window = await ActiveWindowTool(desktop).call({})
        if MACOS:
            # No title without Screen Recording: System Events and Chrome tell it.
            page = "https://www.linkedin.com/feed/"
            self.assertEqual(
                window["data"],
                {"application": "Google Chrome", "title": "Feed | LinkedIn", "url": page},
            )
            self.assertEqual(window["text"], f'Google Chrome: "Feed | LinkedIn"\n[url={page}]\n')
            self.assertEqual(
                self.fakes.calls("osascript")[-1][-4:], ["99", "Google Chrome", "title", "chromium"]
            )
            notes = {"id": 7, "pid": 99, "application": "Notes", "title": "Draft"}
            self.environ({"DESKTOP_FAKE_FRONT": json.dumps({"window": notes})})
            before = len(self.fakes.calls("osascript"))
            notes = await ActiveWindowTool(desktop).call({})
            self.assertEqual(notes["data"], {"application": "Notes", "title": "Draft", "url": None})
            self.assertEqual(len(self.fakes.calls("osascript")), before + 1)
            self.environ({"DESKTOP_FAKE_FRONT": '{"window": null}'})
            nothing = await ActiveWindowTool(desktop).call({})
            self.assertEqual(nothing["data"], {"application": None, "title": None, "url": None})
        else:
            self.assertEqual(
                window["data"], {"application": "Notes", "title": "Draft", "url": None}
            )
            self.assertEqual(window["text"], 'Notes: "Draft"\n')

    async def test_the_selection_is_read_and_says_when_it_was_copied(self) -> None:
        desktop = LocalDesktop()
        # macOS reads the application in front and names it; the primary
        # selection of X11 and Wayland names none.
        app = "Notes" if MACOS else None
        nothing = await SelectedTextTool(desktop).call({})
        self.assertEqual(
            nothing["data"], {"text": "", "truncated": False, "copied": False, "application": app}
        )
        self.assertEqual(
            nothing["text"],
            "No text is selected in Notes.\n" if MACOS else "No text is selected.\n",
        )
        self.environ({"DESKTOP_FAKE_SELECTION": "Bonjour à tous"})
        selected = await SelectedTextTool(desktop).call({})
        self.assertEqual(
            selected["data"],
            {"text": "Bonjour à tous", "truncated": False, "copied": False, "application": app},
        )
        self.assertEqual(
            selected["text"],
            "Bonjour à tous\n[application=Notes]\n" if MACOS else "Bonjour à tous\n",
        )
        cut = SelectedTextTool(LocalDesktop(max_text_bytes=10))
        cut = await cut.call({})
        self.assertEqual(
            cut["data"],
            {"text": "Bonjour à", "truncated": True, "copied": False, "application": app},
        )
        if MACOS:
            self.environ({"DESKTOP_FAKE_WAY": "copied"})
            copied = await SelectedTextTool(desktop).call({})
            self.assertTrue(copied["data"]["copied"])
            self.assertEqual(
                copied["text"],
                "Bonjour à tous\n[application=Notes, copied_to_clipboard=true]\n",
            )
            self.environ(
                {"DESKTOP_FAKE_REFUSE": "osascript is not allowed to send keystrokes. (1002)"}
            )
            with self.assertRaises(AccessRefusedError) as raised:
                await SelectedTextTool(desktop).call({})
            self.assertIn("Command-C", str(raised.exception))
        else:
            # The primary selection: nothing is copied to read it.
            self.assertIn("primary", self.fakes.calls("xclip")[-1])

    async def test_the_volume_is_read_then_changed(self) -> None:
        desktop = LocalDesktop()
        read = await AudioVolumeTool(desktop).call({})
        self.assertEqual(read["data"], {"level": 56, "muted": False})
        self.assertEqual(read["text"], "The volume is 56%.")
        changed = await AudioVolumeTool(desktop).call({"level": 30, "muted": True})
        self.assertEqual(changed["data"], {"level": 30, "muted": True})
        self.assertEqual(changed["text"], "The volume is now 30%, muted.")
        if MACOS:
            self.assertEqual(self.fakes.calls("osascript")[-1][-2:], ["30", "true"])
        else:
            self.assertIn(["set-volume", "@DEFAULT_AUDIO_SINK@", "30%"], self.fakes.calls("wpctl"))
            (self.fakes.bin / "wpctl").unlink()
            louder = await AudioVolumeTool(desktop).call({"level": 45, "muted": False})
            self.assertEqual(louder["data"], {"level": 45, "muted": False})
            self.assertIn(["set-sink-volume", "@DEFAULT_SINK@", "45%"], self.fakes.calls("pactl"))
            # Read in the C locale whatever the host's: "oui" would read unmuted.
            muted = await AudioVolumeTool(desktop).call({"muted": True})
            self.assertEqual(muted["data"], {"level": 45, "muted": True})
        for level in (101, -1, "50", True):
            with self.subTest(level), self.assertRaises(InvalidInputError):
                await AudioVolumeTool(desktop).call({"level": level})

    async def test_media_keys_reach_the_player(self) -> None:
        desktop = LocalDesktop()
        pressed = await MediaControlTool(desktop).call({"action": "play_pause"})
        self.assertEqual(pressed["data"], {"action": "play_pause"})
        self.assertEqual(pressed["text"], "Pressed the play/pause media key.")
        await MediaControlTool(desktop).call({"action": "next"})
        if MACOS:
            self.assertEqual(self.fakes.calls("osascript")[-1][-1], "17")
            self.environ({"DESKTOP_FAKE_REFUSE": "refused"})
            with self.assertRaises(AccessRefusedError) as raised:
                await MediaControlTool(desktop).call({"action": "previous"})
            self.assertIn("Accessibility", str(raised.exception))
        else:
            self.assertEqual(self.fakes.calls("playerctl"), [["play-pause"], ["next"]])
            self.environ({"DESKTOP_FAKE_NO_PLAYER": "1"})
            with self.assertRaises(UnsupportedResourceError) as raised:
                await MediaControlTool(desktop).call({"action": "previous"})
            self.assertIn("No media player is running", str(raised.exception))
        with self.assertRaises(InvalidInputError):
            await MediaControlTool(desktop).call({"action": "louder"})

    async def test_a_timer_runs_here_and_notifies_when_it_ends(self) -> None:
        desktop = LocalDesktop()
        started = await TimerStartTool(desktop).call({"seconds": 1, "label": " Pâtes "})
        self.assertEqual(
            started["data"], {"seconds": 1, "label": "Pâtes", "runs_in": "host", "id": 1}
        )
        self.assertEqual(
            started["text"],
            "Started a 0:01 timer (Pâtes). A notification shows when it ends,"
            " while this application runs.\n[id=1]\n",
        )
        notifier = "osascript" if MACOS else "notify-send"
        for _ in range(100):
            if self.fakes.calls(notifier):
                break
            await asyncio.sleep(0.05)
        self.assertEqual(self.fakes.calls(notifier)[-1][-2:], ["⏱ 0:01", "Pâtes"])
        # Once it rang, it is listed no more.
        listed = await TimerListTool(desktop).call({})
        self.assertEqual(listed["data"], {"timers": []})
        self.assertEqual(listed["text"], "No timer of this application is running.\n")
        refused = (
            {"seconds": 0},
            {"seconds": 86_401},
            {"seconds": 60, "label": "x" * 101},
            {"seconds": 60, "label": "a\nb"},
        )
        for arguments in refused:
            with self.subTest(arguments), self.assertRaises(InvalidInputError):
                await TimerStartTool(desktop).call(arguments)
        with self.assertRaises(InvalidInputError):
            LocalDesktop(timer_shortcut=" ")
        if not MACOS:
            # Checked when the timer starts: nobody waits for its end's error.
            (self.fakes.bin / "notify-send").unlink()
            with self.assertRaises(UnsupportedResourceError) as raised:
                await TimerStartTool(desktop).call({"seconds": 60})
            self.assertIn("notify-send", str(raised.exception))

    async def test_timers_are_listed_and_cancelled_by_number(self) -> None:
        desktop = LocalDesktop()
        with self.assertRaises(InvalidInputError):
            await TimerCancelTool(desktop).call({})
        await TimerStartTool(desktop).call({"seconds": 300, "label": "Pâtes"})
        await TimerStartTool(desktop).call({"seconds": 180})
        listed = await TimerListTool(desktop).call({})
        self.assertEqual(
            listed["data"]["timers"],
            [
                {"id": 1, "seconds": 300, "label": "Pâtes", "remaining_seconds": 300},
                {"id": 2, "seconds": 180, "label": None, "remaining_seconds": 180},
            ],
        )
        self.assertEqual(listed["text"], "1 (Pâtes): 5:00 left of 5:00\n2: 3:00 left of 3:00\n")
        with self.assertRaises(InvalidInputError) as raised:
            await TimerCancelTool(desktop).call({})
        self.assertIn("Several timers are running", str(raised.exception))
        with self.assertRaises(InvalidInputError):
            await TimerCancelTool(desktop).call({"id": 9})
        cancelled = await TimerCancelTool(desktop).call({"id": 2})
        self.assertEqual(cancelled["data"]["cancelled"]["id"], 2)
        self.assertEqual(cancelled["text"], "Cancelled timer 2: 3:00 left of 3:00.")
        # The only one left needs no number.
        only = await TimerCancelTool(desktop).call({})
        self.assertEqual(only["data"]["cancelled"]["label"], "Pâtes")
        self.assertEqual((await TimerListTool(desktop).call({}))["data"], {"timers": []})

    @unittest.skipUnless(MACOS, "The Clock shortcut is a macOS case")
    async def test_a_timer_runs_in_the_clock_app_through_the_named_shortcut(self) -> None:
        desktop = LocalDesktop(timer_shortcut="Minuteur")
        started = await TimerStartTool(desktop).call({"seconds": 300, "label": "Pâtes"})
        self.assertEqual(
            started["data"], {"seconds": 300, "label": "Pâtes", "runs_in": "system", "id": None}
        )
        self.assertEqual(started["text"], "Started a 5:00 timer (Pâtes) in the Clock app.\n")
        listed = await TimerListTool(desktop).call({})
        self.assertIn("Timers in the Clock app are not listed", listed["text"])
        self.assertEqual(self.fakes.calls("shortcuts")[-1][:2], ["run", "Minuteur"])
        self.assertEqual((self.fakes.state / "shortcut-input").read_text(encoding="utf-8"), "300")
        self.environ({"DESKTOP_FAKE_REFUSE": "Error: Le raccourci est introuvable."})
        with self.assertRaises(UnsupportedResourceError) as raised:
            await TimerStartTool(desktop).call({"seconds": 60})
        self.assertIn('"Minuteur"', str(raised.exception))
        self.assertIn("introuvable", str(raised.exception))

    def test_each_tool_says_whether_this_desktop_serves_it(self) -> None:
        desktop = LocalDesktop()
        tools = [
            ScreenCaptureTool,
            CameraListTool,
            CameraCaptureTool,
            ClipboardReadTool,
            ClipboardWriteTool,
            ClipboardPasteTool,
            ActiveWindowTool,
            SelectedTextTool,
            AudioVolumeTool,
            MediaControlTool,
            TimerStartTool,
            TimerListTool,
            TimerCancelTool,
            AppListTool,
            AppOpenTool,
        ]
        self.assertTrue(desktop.is_available())
        self.assertTrue(all(tool(desktop).is_available() for tool in tools))
        self.assertFalse(desktop.supports("no_such_tool"))

    @unittest.skipIf(MACOS, "GNOME, KDE and the absence of a display are Linux cases")
    async def test_a_tool_this_desktop_cannot_serve_says_so_before_any_program_runs(self) -> None:
        desktop = LocalDesktop()
        self.environ({"WAYLAND_DISPLAY": "wayland-0", "XDG_CURRENT_DESKTOP": "ubuntu:GNOME"})
        self.assertFalse(ActiveWindowTool(desktop).is_available())
        self.assertTrue(ClipboardPasteTool(desktop).is_available())
        with self.assertRaises(UnsupportedResourceError) as raised:
            await ActiveWindowTool(desktop).call({})
        self.assertIn("Wayland", str(raised.exception))
        self.assertEqual(self.fakes.calls("xdotool"), [])
        os.environ.pop("WAYLAND_DISPLAY")
        os.environ.pop("DISPLAY")
        self.assertTrue(desktop.is_available())
        self.assertTrue(AudioVolumeTool(desktop).is_available())
        # The cameras are video devices, opened without a display.
        self.assertTrue(CameraListTool(desktop).is_available())
        self.assertTrue(CameraCaptureTool(desktop).is_available())
        self.assertFalse(ClipboardReadTool(desktop).is_available())
        with self.assertRaises(UnsupportedResourceError) as raised:
            await ClipboardReadTool(desktop).call({})
        self.assertIn("graphical session", str(raised.exception))
        self.assertEqual((await AudioVolumeTool(desktop).call({}))["data"]["level"], 56)

    @unittest.skipIf(MACOS, "GNOME and KDE are Linux desktops")
    async def test_gnome_pastes_and_captures_the_screen_through_its_portals(self) -> None:
        # The portals are on the session bus, which the stand-ins leave out.
        self.environ({"WAYLAND_DISPLAY": "wayland-0", "XDG_CURRENT_DESKTOP": "GNOME"})
        desktop = LocalDesktop()
        with self.assertRaises(UnsupportedResourceError) as raised:
            await ClipboardPasteTool(desktop).call({"text": "Merci"})
        self.assertIn("session bus", str(raised.exception))
        self.assertEqual(self.fakes.clipboard(), "Merci")
        with self.assertRaises(UnsupportedResourceError) as raised:
            await ScreenCaptureTool(desktop).call({})
        self.assertIn('target "screen"', str(raised.exception))
        with self.assertRaises(UnsupportedResourceError) as raised:
            await ScreenCaptureTool(desktop).call({"target": "screen"})
        self.assertIn("session bus", str(raised.exception))
        self.assertEqual(self.fakes.calls("grim"), [])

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
        self.assertFalse(ActiveWindowTool(LocalDesktop()).is_available())
        with self.assertRaises(UnsupportedResourceError) as raised:
            await ActiveWindowTool(LocalDesktop()).call({})
        self.assertIn("Wayland", str(raised.exception))
        self.environ({"DESKTOP_FAKE_SELECTION": "choisi"})
        selected = await SelectedTextTool(LocalDesktop()).call({})
        self.assertEqual(selected["data"]["text"], "choisi")
        self.assertIn("--primary", self.fakes.calls("wl-paste")[-1])


@unittest.skipUnless(WINDOWS, "Windows is driven through Win32")
class WindowsDesktopTest(unittest.IsolatedAsyncioTestCase):
    def test_every_tool_is_served_on_windows(self) -> None:
        desktop = LocalDesktop()
        self.assertTrue(desktop.is_available())
        for name in (
            "screen_capture",
            "camera_list",
            "camera_capture",
            "clipboard_paste",
            "active_window",
            "selected_text",
            "audio_volume",
            "media_control",
            "timer_start",
            "app_open",
        ):
            with self.subTest(name):
                self.assertTrue(desktop.supports(name))

    async def test_arguments_are_checked_before_windows_is_reached(self) -> None:
        desktop = LocalDesktop()
        with self.assertRaises(InvalidInputError):
            await ClipboardWriteTool(desktop).call({"text": ""})
        with self.assertRaises(InvalidInputError):
            await AppOpenTool(desktop).call({"url": "file:///C:/Windows/win.ini"})


class BackendTest(unittest.IsolatedAsyncioTestCase):
    async def test_a_backend_reports_each_action_it_lacks(self) -> None:
        backend = DesktopBackend()
        self.assertTrue(backend.is_available())
        self.assertTrue(backend.supports("selected_text"))
        self.assertFalse(backend.supports("no_such_tool"))
        with self.assertRaises(UnsupportedResourceError):
            await ClipboardReadTool(backend).call({})
        with self.assertRaises(UnsupportedResourceError):
            await MediaControlTool(backend).call({"action": "next"})
        with self.assertRaises(InvalidInputError):
            await ClipboardPasteTool(backend).call({"text": ""})
        with self.assertRaises(InvalidInputError):
            await AudioVolumeTool(backend).call({"level": 200})
        with self.assertRaises(UnsupportedResourceError):
            await CameraListTool(backend).call({})
        with self.assertRaises(UnsupportedResourceError):
            await CameraCaptureTool(backend).call({})
        with self.assertRaises(InvalidInputError) as raised:
            await CameraCaptureTool(backend).call({"camera": " "})
        self.assertIn("camera_list", str(raised.exception))

    def test_a_backend_names_the_tools_it_serves(self) -> None:
        class ClipboardOnly(DesktopBackend):
            def supports(self, tool: str) -> bool:
                return tool.startswith("clipboard_")

        self.assertTrue(ClipboardReadTool(ClipboardOnly()).is_available())
        self.assertFalse(ScreenCaptureTool(ClipboardOnly()).is_available())

    def test_limits_must_be_positive(self) -> None:
        with self.assertRaises(InvalidInputError):
            LocalDesktop(max_edge=0)


if __name__ == "__main__":
    unittest.main()
