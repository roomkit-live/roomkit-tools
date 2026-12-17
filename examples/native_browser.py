"""The shared temporary Chrome window and accessible page parser for the voice demos."""

import asyncio
import json
import os
import re
import tempfile
from contextlib import asynccontextmanager
from html import escape
from pathlib import Path
from urllib.parse import quote
from uuid import uuid4

from roomkit_tools import NativeDriver

CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
GOOGLE = "https://www.google.com"
SITES = {"https://www.roomkit.live", "https://roomkit.live"}
ROW = re.compile(
    r'^([ ]*)- \[(\d+)\] (AX\w+)(?: origin=(https?://[\w.:-]+))?(?: ("(?:[^"\\]|\\.)*"))?'
)


class BrowserStartupError(RuntimeError):
    """An actionable, non-sensitive startup failure."""


def page(tree):
    """Only accept the top-level web area. Ignore nested frames and browser UI."""
    root_depth = None
    origin = None
    links, text = [], []
    nested = None
    for line in tree.splitlines():
        match = ROW.match(line)
        if not match:
            continue
        indent, row, role, host, label = match.groups()
        depth = len(indent)
        if root_depth is None:
            if role == "AXWebArea":
                root_depth, origin = depth, host
            continue
        if depth <= root_depth:
            break
        if nested is not None and depth > nested:
            continue
        nested = None
        if role == "AXWebArea":
            nested = depth
        elif label:
            value = json.loads(label)
            if role == "AXLink":
                links.append((host, int(row), value))
            elif role in {"AXHeading", "AXStaticText"}:
                text.append(value)
    return origin, links, text


def browser_environment():
    """Keep provider credentials out of Chrome's inherited environment."""
    return {
        k: v
        for k, v in os.environ.items()
        if k in {"HOME", "USER", "LOGNAME", "PATH", "LANG", "TMPDIR", "__CF_USER_TEXT_ENCODING"}
    }


@asynccontextmanager
async def chrome_window(url, label):
    """Select exactly one fresh window before navigating anywhere."""
    driver = NativeDriver()
    with tempfile.TemporaryDirectory(prefix="rk-chrome-", ignore_cleanup_errors=True) as root:
        folder = Path(root)
        title = f"RoomKit-Voice-{uuid4().hex}"
        document = (
            f"<title>{title}</title><h1>RoomKit</h1>"
            f'<a href="{escape(url, quote=True)}">{escape(label)}</a>'
        )
        proc = await asyncio.create_subprocess_exec(
            CHROME,
            "--user-data-dir=" + str(folder / "profile"),
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
            "--disable-sync",
            "--disable-background-networking",
            "--force-renderer-accessibility=complete",
            "--window-size=1024,730",
            "--new-window",
            "data:text/html;charset=utf-8," + quote(document, safe=""),
            env=browser_environment(),
            stdout=asyncio.subprocess.DEVNULL,
            stderr=asyncio.subprocess.DEVNULL,
        )
        try:
            for _ in range(100):
                listing = (await driver.list_windows({}))["data"]
                matches = [
                    w
                    for w in listing["windows"]
                    if w["title"] == title and w["application"] == "Google Chrome"
                ]
                if listing["truncated"] or len(matches) > 1:
                    raise BrowserStartupError(
                        "Could not identify a unique temporary Chrome window."
                    )
                if matches and proc.returncode is None:
                    await asyncio.sleep(0.7)
                    yield driver, matches[0]["window_id"]
                    return
                await asyncio.sleep(0.1)
            raise BrowserStartupError(
                "Check Chrome and macOS Screen Recording access for window titles."
            )
        finally:
            driver.stop()
            if proc.returncode is None:
                proc.terminate()
                try:
                    await asyncio.wait_for(proc.wait(), 5)
                except TimeoutError:
                    proc.kill()
                    await proc.wait()
