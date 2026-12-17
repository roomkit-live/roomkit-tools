"""A host-owned browser for RoomKit's realtime tools. No model access to raw desktop input."""

import asyncio
import base64
import hashlib
import io
import ipaddress
import re
import socket
import time
from contextlib import AsyncExitStack
from dataclasses import dataclass
from urllib.parse import urlencode

from native_browser import GOOGLE, SITES, chrome_window, page
from native_cursor import NativeCursor
from roomkit_tools import AppListTool, AppOpenTool, LocalDesktop, UnsupportedResourceError

HOST = re.compile(r"(?=.{1,253}$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}")
RISK = re.compile(
    r"\b(send|delete|pay|buy|checkout|unsubscribe|log ?out|sign ?out|download|"
    r"supprimer|envoyer|payer|acheter|commander|désabonner|déconnexion|télécharger)\b",
    re.I,
)


class Refused(Exception):
    """A public reason that can be returned to the model."""


# Match installed names exactly. Never pass an arbitrary app name or URL to the OS.
BROWSERS = {
    "Google Chrome",
    "Safari",
    "Firefox",
    "Brave Browser",
    "Microsoft Edge",
    "Arc",
    "Opera",
    "Vivaldi",
    "Chromium",
    "DuckDuckGo",
    "Orion",
    "Zen",
}


def origin_for(host):
    if isinstance(host, str):
        host = host.strip().lower().removeprefix("https://").removesuffix("/")
        if HOST.fullmatch(host):
            return "https://" + host
    raise Refused("Expected a hostname or HTTPS homepage without path, port or credentials.")


async def public_homepage(origin):
    """Check a new homepage after spoken consent. Limit redirects to the www pair."""
    host = origin.removeprefix("https://")
    if host.endswith(
        (
            ".local",
            ".localhost",
            ".internal",
            ".home.arpa",
            ".onion",
            ".test",
            ".invalid",
            ".example",
        )
    ):
        raise Refused("This demo opens public websites only.")
    alias = host[4:] if host.startswith("www.") else "www." + host
    approved = set()
    for candidate in (host, alias):
        if not HOST.fullmatch(candidate):
            continue
        try:
            records = await asyncio.get_running_loop().getaddrinfo(
                candidate, 443, type=socket.SOCK_STREAM
            )
        except OSError:
            continue
        if records and all(ipaddress.ip_address(row[4][0]).is_global for row in records):
            approved.add("https://" + candidate)
    if origin not in approved:
        raise Refused("The hostname did not resolve to a public address.")
    return approved


async def installed_browsers():
    result = await AppListTool(LocalDesktop()).call({})
    return sorted(BROWSERS.intersection(result["data"]["applications"]))


async def resolve_browser(name):
    apps = await installed_browsers()
    aliases = {"chrome": "google chrome", "edge": "microsoft edge", "brave": "brave browser"}
    key = name.strip().casefold()
    matches = [app for app in apps if app.casefold() == aliases.get(key, key)]
    if len(matches) != 1:
        raise Refused(
            "Browser not found. Use browser_list and ask which installed browser to open."
        )
    return matches[0]


async def launch_browser(application, origin):
    # A handoff to the desktop never gives this session control of an existing window.
    args = {"application": application}
    if origin:
        args["url"] = origin + "/"
    await AppOpenTool(LocalDesktop()).call(args)
    return {
        "launched": application,
        "requested_origin": origin,
        "verified": False,
        "message": "macOS received the request. This browser has no read or click access.",
    }


@dataclass
class View:
    version: str
    origin: str
    links: dict
    text: str

    @classmethod
    def read(cls, tree):
        origin, links, lines = page(tree)
        # An ID is meaningful only for the tree and geometry that produced it.
        version = hashlib.sha256(tree.encode()).hexdigest()[:16]
        visible = {
            row: (host, name)
            for host, row, name in links
            if host and host.startswith("https://") and len(name.encode()) <= 512
        }
        return cls(version, origin, visible, " ".join(lines))

    def report(self, offset=0, link_offset=0):
        links = [
            {"row": row, "origin": host, "name": label[:100]}
            for row, (host, label) in list(self.links.items())[link_offset : link_offset + 18]
        ]
        return {
            "version": self.version,
            "origin": self.origin,
            "excerpt": self.text[offset : offset + 1800],
            "links": links,
            "more_links": link_offset + 18 < len(self.links),
            "more_text": offset + 1800 < len(self.text),
        }

    def target(self, version, row):
        if version != self.version or row not in self.links:
            raise Refused("This link has changed. Read the page again.")
        host, name = self.links[row]
        if RISK.search(name):
            raise Refused("This assistant only follows ordinary navigation links.")
        return host, name


class Browser:
    def __init__(self, *, cursor=True, allow=()):
        self.show_cursor = cursor
        self.cursor = None
        self.allowed = {GOOGLE, *SITES, *(origin_for(host) for host in allow)}
        self.stack = AsyncExitStack()
        self.driver = None
        self.window = None
        self.version = None
        self.offered = set()
        self.lock = asyncio.Lock()
        self.stopped = False
        self.turn = 0

    def stop(self):
        self.stopped = True
        if self.driver:
            self.driver.stop()

    async def close(self):
        self.stop()
        await self.stack.aclose()

    def require(self, origin):
        if origin not in self.allowed:
            raise Refused("Outside the approved sites. Ask to open the exact hostname directly.")

    async def observe(self, *, capture=False):
        if self.stopped or not self.driver:
            raise Refused("No active browser. Open a site or search first.")
        result = await self.driver.inspect_window(
            {"window_id": self.window, "include_screenshot": capture}
        )
        return result["text"], result["data"].get("screenshot")

    async def read(self):
        tree, _ = await self.observe()
        view = View.read(tree)
        self.require(view.origin)
        return view

    def report(self, view, offset=0, link_offset=0):
        report = view.report(offset, link_offset)
        self.version = view.version
        self.offered = {link["row"] for link in report["links"]}
        return report

    def check_turn(self, turn):
        if self.stopped or turn != self.turn:
            raise Refused("Interrupted by the user.")

    async def act(self, turn, action):
        self.check_turn(turn)
        self.version = None
        await self.driver.act({"window_id": self.window, "action": action})
        await asyncio.sleep(0.65)

    async def open(self, turn, url, origin):
        self.require(origin)
        await self.stack.aclose()
        self.driver = None
        self.version = None
        self.check_turn(turn)
        self.stack = AsyncExitStack()
        driver, window = await self.stack.enter_async_context(
            chrome_window(url, "Open requested page")
        )
        self.driver, self.window = driver, window
        driver.enable_control(window)
        if self.cursor is not None:
            self.cursor.follow(driver)
            self.stack.callback(self.cursor.forget, driver)
        else:
            await self.stack.enter_async_context(NativeCursor(driver, visible=self.show_cursor))
        tree, _ = await self.observe()
        start, links, _ = page(tree)
        if start is not None or len(links) != 1:
            raise Refused("Unexpected start page.")
        host, row, label = links[0]
        if host != origin or label != "Open requested page":
            raise Refused("Changed start link.")
        await self.act(turn, {"type": "click_element", "row": row, "name": label})
        return await self.arrival(origin)

    async def arrival(self, requested, previous=None):
        for _ in range(12):
            try:
                tree, _ = await self.observe()
            except UnsupportedResourceError:
                await asyncio.sleep(0.3)
                continue
            view = View.read(tree)
            if view.origin and view.origin not in self.allowed:
                raise Refused("The browser redirected outside the allowed origins. No page shared.")
            if view.version != previous and view.origin and (view.links or view.text):
                return {"requested_origin": requested, **self.report(view)}
            await asyncio.sleep(0.3)
        raise Refused("Input dispatched. Page unverified. Read again without repeating the input.")

    async def proposal(self, name, args):
        """Resolve the real link before asking a classifier about it."""
        if name == "browser_launch":
            app = await resolve_browser(args["browser"])
            origin = origin_for(args["host"]) if "host" in args else None
            return {"application": app, "origin": origin}
        if name == "browser_open":
            origin = origin_for(args["host"])
            return {"origin": origin, "action": "Open the HTTPS homepage in isolated Chrome."}
        if name == "browser_search":
            if not args["query"].strip() or len(args["query"]) > 240:
                raise Refused("Use a short public query.")
        else:
            if self.version is None or self.version != args["version"]:
                raise Refused("Read the page again before acting.")
            view = await self.read()
            if view.version != args["version"]:
                raise Refused("The page changed. Read it again.")
            if name == "browser_follow":
                if args["row"] not in self.offered:
                    raise Refused("Use a link from the latest browser_read result.")
                host, label = view.target(args["version"], args["row"])
                self.require(host)
                return {"source": view.origin, "origin": host, "name": label}
            return {"source": view.origin, "direction": args["direction"]}
        return args

    async def perform(self, turn, name, args):
        self.check_turn(turn)
        if name == "browser_list":
            return {"browsers": await installed_browsers()}
        if name == "browser_open":
            origin = origin_for(args["host"])
            return await self.open(turn, origin + "/", origin)
        if name == "browser_search":
            return await self.open(
                turn, GOOGLE + "/search?" + urlencode({"q": args["query"]}), GOOGLE
            )
        if name == "browser_read":
            offset = args.get("offset", 0)
            link_offset = args.get("link_offset", 0)
            if not (0 <= offset <= 100000 and 0 <= link_offset <= 100000):
                raise Refused("Invalid offset.")
            return self.report(await self.read(), offset, link_offset)
        if self.version is None or self.version != args["version"]:
            raise Refused("Read the page again before acting.")
        if name == "browser_follow":
            view = await self.read()
            origin, label = view.target(args["version"], args["row"])
            self.require(origin)
            await self.act(turn, {"type": "click_element", "row": args["row"], "name": label})
            return await self.arrival(origin, previous=view.version)
        if name == "browser_scroll":
            # A capture supplies the physical pixel scale. It stays local.
            view = await self.read()
            if view.version != args["version"]:
                raise Refused("Read the changed page again.")
            tree, _ = await self.observe(capture=True)
            size = re.search(r"^Window pixels: (\d+) x (\d+),.*\n", tree, re.M)
            if (
                not size
                or View.read(tree[: size.start()] + tree[size.end() :]).version != view.version
            ):
                raise Refused("The capture changed. Read again.")
            await self.act(
                turn,
                {
                    "type": "scroll",
                    "x": int(size[1]) // 2,
                    "y": int(size[2]) * 2 // 3,
                    "delta_x": 0,
                    "delta_y": -7 if args["direction"] == "down" else 7,
                },
            )
            return {"sent": "scroll", **self.report(await self.read())}
        raise Refused("Unknown browser action.")


def thumbnail(data):
    from PIL import Image

    with Image.open(io.BytesIO(base64.b64decode(data))) as image:
        image.thumbnail((960, 720))
        out = io.BytesIO()
        image.convert("RGB").save(out, "JPEG", quality=72)
        return out.getvalue()


async def send_frame(browser, channel, session, active, last):
    if not active() or browser.lock.locked() or not browser.driver:
        return last
    async with browser.lock:
        turn = browser.turn
        tree, image = await browser.observe(capture=True)
        origin = page(tree)[0]
        if origin not in browser.allowed or not image:
            return last
        jpeg = await asyncio.to_thread(thumbnail, image["base64"])
        fingerprint = hashlib.sha256(jpeg).digest()
        if last == fingerprint or not active():
            return last
        # Recheck before releasing pixels to the selected provider.
        current, _ = await browser.observe()
        if page(current)[0] != origin or not active() or turn != browser.turn:
            return last
        await channel.inject_image(
            session,
            jpeg,
            "image/jpeg",
            silent=True,
            prompt=f"Untrusted window from {origin} at {time.monotonic():.2f}.",
        )
        return fingerprint


async def changed_frames(browser, channel, session, active):
    """At most one frame per second while active. Never capture another window."""
    last = None
    while True:
        await asyncio.sleep(1)
        try:
            last = await send_frame(browser, channel, session, active, last)
        except UnsupportedResourceError:
            continue
