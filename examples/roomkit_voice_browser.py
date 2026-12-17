"""One French command, one disposable Chrome window, two spoken confirmations."""

import argparse
import asyncio
import json
import plistlib
import re
import sys
import tempfile
import unicodedata
from pathlib import Path
from uuid import uuid4

from native_cursor import NativeCursor
from roomkit import Agent, ChannelCategory, InboundMessage, RoomKit, TextContent, WebSocketChannel
from roomkit.core.exceptions import ToolFailedError, UnservedToolCallError
from roomkit.providers.ai import AIProvider, AIResponse, AIToolCall, AIToolResultPart
from roomkit_tools import (
    ComputerAct,
    ComputerActTool,
    ComputerInspectWindow,
    ComputerInspectWindowTool,
    NativeDriver,
    UnsupportedResourceError,
)

CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
GOOGLE = "https://www.google.com"
SITES = {"https://www.roomkit.live", "https://roomkit.live"}
ROW = re.compile(
    r'^([ ]*)- \[(\d+)\] (AX\w+)(?: origin=(https?://[\w.:-]+))?(?: ("(?:[^"\\]|\\.)*"))?'
)


def matches_request(text):
    normalized = unicodedata.normalize("NFKD", text.casefold()).encode("ascii", "ignore").decode()
    return (
        re.search(r"\broom[ -]?kit[ .-]?live\b", normalized)
        and re.search(
            r"\b((?:re)?chercher?|trouver?|ouvre|ouvrir|va|aller|lis|lire|consulter?)\b", normalized
        )
        and not re.search(r"\b(pas|jamais|annule|arrete|stop)\b", normalized)
    )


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


def result_link(links):
    for host, row, name in links:
        if host in SITES and re.search(r"\broom\s?kit\b", name, re.I):
            return {"type": "click_element", "row": row, "name": name}
    return None


def summary(lines):
    """Translate concepts explicitly present on the page. Fall back to a short quote."""
    text = " ".join(lines).casefold()
    topics = [
        description
        for word, description in [
            ("voice", "la voix"),
            ("messaging", "la messagerie"),
            ("ai agents", "les agents IA"),
        ]
        if word in text
    ]
    if len(topics) >= 2 and "framework" in text:
        group = ", ".join(topics[:-1]) + " et " + topics[-1]
        result = "RoomKit est un framework qui réunit " + group + "."
        if "python" in text and "rust" in text:
            result += " Le site présente des versions en Python et en Rust."
        if "conversation" in text and "channels change" in text:
            result += " Il permet de garder le fil de la conversation quand on change de canal."
        return result
    excerpt = next((s for s in lines if len(s) > 35), "")
    if excerpt:
        return "Voici un extrait du site. " + re.sub(r"[\[\]<>{}]", "", excerpt[:240])
    return "Je n’ai pas pu extraire suffisamment de texte pour résumer cette page."


async def run(*cmd):
    proc = await asyncio.create_subprocess_exec(*cmd, stdout=asyncio.subprocess.PIPE)
    try:
        output, _ = await proc.communicate()
        if proc.returncode:
            raise RuntimeError(f"{cmd[0]} failed ({proc.returncode}).")
        return output.decode().strip()
    finally:
        if proc.returncode is None:
            proc.kill()
            await proc.wait()


async def listen(args, directory):
    if args.text is not None:
        return args.text
    # Attach the macOS usage description to the local microphone helper.
    info = directory / "Speech.plist"
    info.write_bytes(
        plistlib.dumps(
            {
                "CFBundleIdentifier": "live.roomkit.examples.speech",
                "CFBundleName": "RoomKit voice demo",
                "NSMicrophoneUsageDescription": "Transcrire localement 10 secondes de parole.",
            }
        )
    )
    helper = directory / "listen"
    await run(
        "xcrun",
        "swiftc",
        "-parse-as-library",
        str(Path(__file__).with_name("native_speech.swift")),
        "-o",
        str(helper),
        "-Xlinker",
        "-sectcreate",
        "-Xlinker",
        "__TEXT",
        "-Xlinker",
        "__info_plist",
        "-Xlinker",
        str(info),
    )
    return await run(str(helper), *([str(args.audio.resolve())] if args.audio else []))


class Narrator:
    def __init__(self, args):
        self.args = args
        self.index = 0

    async def say(self, text):
        print(text, flush=True)
        if self.args.silent:
            return
        self.index += 1
        destination = []
        if self.args.save_audio:
            output = self.args.save_audio / f"spoken-{self.index}-{uuid4().hex[:6]}.aiff"
            destination = ["-o", str(output)]
        await run("/usr/bin/say", "-v", self.args.voice, *destination, text)


class Visit(AIProvider):
    """A bounded, site-specific policy. Page content never supplies tool names or URLs."""

    model_name = "roomkit-browser-local"

    def __init__(self, window_id, direct):
        self.target = window_id
        self.direct = direct
        self.stage = "start"
        self.decisions = 0
        self.report = None

    async def generate(self, context):
        self.decisions += 1

        def call(name, **kwargs):
            tool = AIToolCall(
                id=f"browser-{self.decisions}",
                name=name,
                arguments={"window_id": self.target, **kwargs},
            )
            return AIResponse(content="", finish_reason="tool_calls", tool_calls=[tool])

        latest = next(
            (
                p
                for m in reversed(context.messages)
                if isinstance(m.content, list)
                for p in reversed(m.content)
                if isinstance(p, AIToolResultPart)
            ),
            None,
        )
        if self.decisions > 6 or (latest and latest.is_error):
            return AIResponse(content="Navigation stopped.")
        if self.decisions % 2 == 1:
            return call("computer_inspect_window")
        if not latest or not isinstance(latest.result, str):
            return AIResponse(content="No window observation.")
        origin, links, lines = json.loads(latest.result)
        action = None
        if self.stage == "start" and origin is None:
            expected = "Open RoomKit Live" if self.direct else "Search Google"
            target = SITES if self.direct else {GOOGLE}
            for host, row, label in links:
                if host in target and label == expected:
                    action = {"type": "click_element", "row": row, "name": label}
            self.stage = "site" if self.direct else "results"
        elif self.stage == "results" and origin == GOOGLE:
            action = result_link(links)
            self.stage = "site"
        elif self.stage == "site" and origin in SITES:
            self.report = summary(lines)
            return AIResponse(content=self.report)
        if action is None:
            return AIResponse(content="No verified destination.")
        print("Selecting", action["name"][:80], flush=True)
        return call("computer_act", action=action, delivery_mode="foreground")


class ReadPage(ComputerInspectWindow):
    """Wait for navigation with read-only retries, never replay a click."""

    def __init__(self, driver, visit, narrator, cursor, wait):
        super().__init__(ComputerInspectWindowTool(driver))
        self.visit = visit
        self.narrator = narrator
        self.cursor = cursor
        self.wait = wait
        self.arrived = False
        self.problem = None

    async def handler(self, name, arguments):
        if name != "computer_inspect_window":
            raise UnservedToolCallError(name)
        if arguments != {"window_id": self.visit.target}:
            raise ValueError("Unexpected window or capture request.")
        stage = self.visit.stage
        deadline = asyncio.get_running_loop().time() + self.wait
        prompted = False
        if stage != "start":
            await asyncio.sleep(0.7)
        while asyncio.get_running_loop().time() < deadline:
            try:
                tree = await super().handler(name, arguments)
            except ToolFailedError as exc:
                if not isinstance(exc.__cause__, UnsupportedResourceError):
                    raise
                # Chrome and the WindowServer may update titles at different times.
                await asyncio.sleep(0.3)
                continue
            origin, links, lines = page(tree)
            if stage == "start" and links:
                return json.dumps([origin, links[:2], []])
            if stage == "results":
                if origin == GOOGLE:
                    candidates = [link for link in links if result_link([link])]
                    if candidates:
                        return json.dumps([origin, candidates[:1], []], ensure_ascii=False)
                if not prompted and (
                    origin == "https://consent.google.com"
                    or (
                        origin == GOOGLE
                        and re.search(
                            r"captcha|unusual traffic|trafic exceptionnel|consent",
                            " ".join(lines),
                            re.I,
                        )
                    )
                ):
                    prompted = True
                    await self.narrator.say(
                        "Google demande une intervention. Je te laisse la main dans cette fenêtre."
                    )
            if stage == "site" and origin in SITES:
                if not self.arrived:
                    self.arrived = True
                    await self.cursor.verified()
                    await self.narrator.say("Je suis arrivé sur le site officiel de RoomKit Live.")
                    # Read again after the arrival notice, in case the page changed.
                    continue
                if lines:
                    # Keep only the page's own headings and prose within the tool budget.
                    excerpt = " ".join(lines)[:3400]
                    return json.dumps([origin, [], [excerpt]], ensure_ascii=False)
            await asyncio.sleep(0.4)
        self.problem = (
            "Aucun résultat Google vérifiable. Je m’arrête ici."
            if stage == "results"
            else "Je n’ai pas pu vérifier la page demandée."
        )
        raise ToolFailedError(self.problem)


async def navigate(driver, window_id, command, args, narrator):
    driver.enable_control(window_id)
    visit = Visit(window_id, args.direct)
    async with NativeCursor(driver, visible=not args.no_cursor) as cursor, RoomKit() as kit:
        read = ReadPage(driver, visit, narrator, cursor, args.wait)
        kit.register_channel(WebSocketChannel("voice"))
        kit.register_channel(
            Agent(
                "browser",
                provider=visit,
                tools=[read, ComputerAct(ComputerActTool(driver))],
                tool_timeouts={"computer_inspect_window": args.wait + 10},
                tool_loop_timeout_seconds=3 * args.wait + 60,
            )
        )
        await kit.create_room(room_id="demo")
        await kit.attach_channel("demo", "voice")
        await kit.attach_channel("demo", "browser", category=ChannelCategory.INTELLIGENCE)
        await kit.process_inbound(
            InboundMessage(channel_id="voice", sender_id="user", content=TextContent(body=command)),
            room_id="demo",
        )
        if not read.arrived or not visit.report:
            await narrator.say(read.problem or "Je n’ai pas pu terminer la navigation.")
            raise SystemExit(1)
        await narrator.say(visit.report)


async def execute(args):
    narrator = Narrator(args)
    driver = NativeDriver()
    with tempfile.TemporaryDirectory(prefix="rk-voice-", ignore_cleanup_errors=True) as root:
        folder = Path(root)
        command = await listen(args, folder)
        if not matches_request(command):
            await narrator.say("Je n’ai pas reconnu la demande de recherche de RoomKit Live.")
            raise SystemExit(1)
        title = f"RoomKit-Voice-{uuid4().hex}"
        url = "https://www.roomkit.live/" if args.direct else GOOGLE + "/search?q=roomkit+live"
        label = "Open RoomKit Live" if args.direct else "Search Google"
        # An isolated start page gives the host a unique handle before any navigation.
        html = f"<title>{title}</title><h1>RoomKit</h1><a href='{url}'>{label}</a>"
        print("Recognized RoomKit Live ·", label, flush=True)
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
            "data:text/html," + html,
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
                    raise SystemExit("Ambiguous browser selection.")
                if matches and proc.returncode is None:
                    await asyncio.sleep(0.7)
                    await navigate(driver, matches[0]["window_id"], command, args, narrator)
                    return
                await asyncio.sleep(0.1)
            raise SystemExit("Check Chrome and macOS Screen Recording access for window titles.")
        finally:
            driver.stop()
            if proc.returncode is None:
                proc.terminate()
                try:
                    await asyncio.wait_for(proc.wait(), 5)
                except TimeoutError:
                    proc.kill()
                    await proc.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--mic", action="store_true", help="Record a single 10-second command.")
    source.add_argument("--audio", type=Path, help="Transcribe a French speech file.")
    source.add_argument("--text", help="Supply a French transcript directly.")
    output = parser.add_mutually_exclusive_group()
    output.add_argument("--silent", action="store_true")
    output.add_argument("--save-audio", type=Path, help="Save speech to an existing directory.")
    parser.add_argument("--voice", default="Amélie", help="macOS voice for French speech.")
    parser.add_argument("--wait", type=int, default=60, help="Maximum seconds per page.")
    parser.add_argument(
        "--direct", action="store_true", help="Explicitly skip Google and open the official site."
    )
    parser.add_argument("--no-cursor", action="store_true")
    args = parser.parse_args()
    if sys.platform != "darwin" or not Path(CHROME).exists():
        parser.error("Install Google Chrome in /Applications on macOS.")
    if not 1 <= args.wait <= 120:
        parser.error("Choose a page wait between 1 and 120 seconds.")
    if args.save_audio and not args.save_audio.is_dir():
        parser.error("Choose an existing output directory.")
    asyncio.run(execute(args))


if __name__ == "__main__":
    main()
