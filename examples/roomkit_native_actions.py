"""Exercise RoomKit's native macOS actions in a temporary AppKit window."""

import argparse
import asyncio
import json
import re
import sys
from pathlib import Path
from uuid import uuid4

from roomkit import Agent, ChannelCategory, InboundMessage, RoomKit, TextContent, WebSocketChannel
from roomkit.core.exceptions import ToolRefusedError
from roomkit.providers.ai import AIProvider, AIResponse, AIToolCall, AIToolResultPart
from roomkit_tools import (
    ComputerAct,
    ComputerActTool,
    ComputerInspectWindow,
    ComputerInspectWindowTool,
    ComputerListWindowsTool,
    NativeDriver,
)


async def select_sample(driver, title):
    listing = ComputerListWindowsTool(driver)
    for _ in range(80):
        data = (await listing.call({}))["data"]
        matches = [w for w in data["windows"] if w["title"] == title]
        if data["truncated"] or len(matches) > 1:
            raise SystemExit("Could not uniquely identify the sample.")
        if matches:
            return matches[0]["window_id"]
        await asyncio.sleep(0.05)
    raise SystemExit("Check window visibility and Screen Recording access for window titles.")


class DemoAct(ComputerAct):
    """Put a visual cue in front of the actual RoomKit handler in this demo only."""

    def __init__(self, driver, sample):
        super().__init__(ComputerActTool(driver))
        self.sample = sample
        self.pixels = {}
        self.drag_ready = asyncio.Event()

    @property
    def visible(self):
        return self.sample.stdin is not None

    async def wait_for(self, event):
        async with asyncio.timeout(5):
            line = await self.sample.stdout.readline()
            if line != (event + "\n").encode():
                raise RuntimeError(f"Expected {event!r} from the sample, received {line!r}.")

    async def notify(self, action, **details):
        if self.visible:
            cue = json.dumps({"action": action, **details})
            self.sample.stdin.write((cue + "\n").encode())
            await self.sample.stdin.drain()

    async def feedback(self, state):
        if self.visible:
            await self.notify(state)
            await asyncio.sleep(0.65)

    async def handler(self, name, arguments):
        action = arguments["action"]
        kind = action["type"]
        if self.visible:
            # Send only the control label or coordinates. Never mirror typed text.
            if kind in {"click", "drag", "scroll"}:
                prefix = "from_" if kind == "drag" else ""
                await self.notify(
                    kind, x=action[prefix + "x"], y=action[prefix + "y"], **self.pixels
                )
            else:
                await self.notify(kind, name=action.get("name"))
            await self.wait_for("landed")
        if kind == "drag":
            self.drag_ready.set()
        try:
            result = await super().handler(name, arguments)
        except ToolRefusedError:
            await self.feedback("blocked")
            raise
        if self.visible:
            if kind in {"click", "scroll"}:
                await self.wait_for("aligned")
            await asyncio.sleep(0.32)
        return result


def named_control(tree, name):
    rows = re.findall(r'\[(\d+)\] AX\w+ "' + re.escape(name) + '"', tree)
    if len(rows) != 1:
        raise ValueError(f"Could not identify {name!r} in the sample.")
    return {"type": "click_element", "row": int(rows[0]), "name": name}


class OrderProvider(AIProvider):
    """A local, bounded decision loop for this form. No network or model credentials."""

    model_name = "local-order-demo"

    def __init__(self, window_id):
        self.window_id = window_id
        self.turns = 0
        self.focus_requested = False
        self.sent = False
        self.submitted = False
        self.order = None
        self.verified = None

    async def generate(self, context):
        self.turns += 1
        if self.turns > 9:
            return AIResponse(content="Stopped waiting for the form.")

        def call(name, **args):
            tool = AIToolCall(
                id=f"step-{self.turns}",
                name=name,
                arguments={"window_id": self.window_id, **args},
            )
            return AIResponse(content="", finish_reason="tool_calls", tool_calls=[tool])

        def inspect():
            return call("computer_inspect_window")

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
        if latest is None:
            return inspect()
        if latest.is_error or not isinstance(latest.result, str):
            return AIResponse(content="Stopped after tool failure.")
        tree = latest.result
        if self.submitted and f'AXStaticText "Accepted · {self.order}"' in tree:
            self.verified = self.order
            return AIResponse(content=f"Verified order {self.order}.")
        match = re.search(r'AXStaticText "Order (RK-\d{6})"', tree)
        if not match:
            return inspect()
        code = match[1]
        if self.order and code != self.order:
            return AIResponse(content="Order changed during entry.")
        self.order = code

        # Send each input at most once. If the UI hasn't updated, only read again.
        if self.submitted:
            return inspect()
        if f'AXTextField "Message" "{code}"' in tree:
            self.submitted = True
            action = named_control(tree, "Check result")
        elif self.sent:
            return inspect()
        elif not self.focus_requested:
            self.focus_requested = True
            action = named_control(tree, "Message")
        else:
            self.sent = True
            action = {"type": "type_text", "text": code}
        print(f"Order {code}  →  {action['type']}")
        return call("computer_act", action=action, observe="tree", delivery_mode="foreground")


async def fill_order(window_id, inspect, act):
    provider = OrderProvider(window_id)
    async with RoomKit() as kit:
        kit.register_channel(WebSocketChannel("chat"))
        kit.register_channel(
            Agent("operator", provider=provider, tools=[ComputerInspectWindow(inspect), act])
        )
        await kit.create_room(room_id="demo")
        await kit.attach_channel("demo", "chat")
        await kit.attach_channel("demo", "operator", category=ChannelCategory.INTELLIGENCE)
        await kit.process_inbound(
            InboundMessage(
                channel_id="chat",
                sender_id="user",
                content=TextContent(body="Copy the displayed order number and verify it."),
            ),
            room_id="demo",
        )
    if not provider.verified:
        raise SystemExit("The agent could not verify the order.")
    print(f"Verified {provider.verified} after {provider.turns} decisions.")
    await act.feedback("verified")


async def exercise(driver, window_id, sample, *, pointer, agent):
    # Only the host chooses the target. The RoomKit handler has no tool to rebind it.
    driver.enable_control(window_id)
    target = {"window_id": window_id}
    inspect = ComputerInspectWindowTool(driver)
    act = DemoAct(driver, sample)

    async def read(pixels=False):
        result = await inspect.call({**target, "include_screenshot": pixels})
        return result["text"]

    async def send(action, *, foreground=False, expect=None):
        args = {**target, "action": action, "observe": "tree"}
        if foreground:
            args["delivery_mode"] = "foreground"
        # Same callable a RoomKit agent invokes. A script supplies deterministic inputs.
        after = await act.handler("computer_act", args)
        print(f"{action['type']:16} {after.splitlines()[0]}")
        if expect is not None:
            await verify(expect, after)

    async def verify(expect, after=""):
        # Delivery can precede UI updates. Repeat only the observation.
        for _ in range(40):
            if expect in after:
                print(f"{'verified':>16} {expect}")
                return
            await asyncio.sleep(0.05)
            after = await read()
        raise SystemExit(f"The sample never showed {expect!r}.")

    async def choose(name, **options):
        tree = await read()
        await send(named_control(tree, name), **options)

    # AppKit populates title-bar accessibility children after ordering the
    # window. Give the sample two matching reads before the first input.
    previous = await read()
    for _ in range(10):
        await asyncio.sleep(0.3)
        current = await read()
        if current == previous:
            break
        previous = current
    else:
        raise SystemExit("The sample window did not settle.")
    if agent:
        await fill_order(window_id, inspect, act)
        if not pointer:
            return
    else:
        await choose("Check result", expect="Checked 1 ·")
        await choose("Message", foreground=True)
        await send({"type": "type_text", "text": "Voilà été 42"}, expect='"Voilà été 42"')
        await send({"type": "press_key", "key": "backspace"}, expect='"Voilà été 4"')
        await choose("Focus private", expect='"Protected focus"')
        # Even a navigation key must be refused in the sample's protected field.
        try:
            await send({"type": "press_key", "key": "right"})
        except ToolRefusedError as error:
            if "protected control" not in str(error):
                raise
            print("        verified protected field refused input")
        else:
            raise SystemExit("Expected a protected field.")
        await choose("Check result", expect="Checked 2 · Voilà été 4")

    if pointer:
        # The fixture reserves its bottom strip for pointer tests on every display scale.
        async def point():
            image = await read(pixels=True)
            width, height = map(int, re.search(r"Window pixels: (\d+) x (\d+)", image).groups())
            act.pixels = {"width": width, "height": height}
            return int(width * 0.3), int(height * 0.89)

        x, y = await point()
        await send({"type": "click", "x": x, "y": y}, expect='"Clicked"')
        x, y = await point()
        await send(
            {"type": "scroll", "x": x, "y": y, "delta_x": 0, "delta_y": -2}, expect='"Scrolled -2"'
        )

        async def drag(*, interrupt):
            x, y = await point()
            action = {"type": "drag", "from_x": x, "from_y": y, "to_x": x * 2, "to_y": y}
            act.drag_ready.clear()
            async with asyncio.TaskGroup() as group:
                task = group.create_task(send(action))
                # Wait for the actual first drag event before testing cancellation.
                await act.drag_ready.wait()
                if act.visible:
                    await act.wait_for("aligned")
                await act.wait_for("dragging")
                if interrupt:
                    driver.stop()
            if task.cancelled() != interrupt:
                raise SystemExit("Unexpected cancellation state.")
            await verify('"Released at start"' if interrupt else '"Dropped"')

        await drag(interrupt=False)

    frame = await read()
    x, y = re.search(r"x=(-?\d+), y=(-?\d+)", frame).groups()
    await send(
        {"type": "set_window_frame", "x": int(x), "y": int(y), "width": 460, "height": 336},
        expect="width=460, height=336",
    )

    if pointer:
        await drag(interrupt=True)
    if act.visible and pointer:
        await asyncio.sleep(0.55)
    await act.feedback("verified")


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--pointer", action="store_true", help="Also capture and test pointer input."
    )
    parser.add_argument(
        "--no-cursor", action="store_true", help="Run without the visual companion or its pauses."
    )
    parser.add_argument(
        "--agent",
        action="store_true",
        help="Use a local RoomKit agent to complete a randomized order form.",
    )
    args = parser.parse_args()
    if sys.platform != "darwin":
        raise SystemExit("This example needs macOS and the Swift toolchain.")
    driver = NativeDriver()
    title = f"RoomKit · Native actions · {uuid4().hex[:12]}"
    sample = await asyncio.create_subprocess_exec(
        "xcrun",
        "swift",
        str(Path(__file__).with_name("native_actions.swift")),
        title,
        *(["--agent"] if args.agent else []),
        *(["--pointer"] if args.pointer else []),
        *([] if args.no_cursor else ["--cursor"]),
        stdin=asyncio.subprocess.DEVNULL if args.no_cursor else asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE,
    )
    try:
        async with asyncio.timeout(60):
            if await sample.stdout.readline() != b"ready\n":
                raise SystemExit("Could not open the sample.")
            window = await select_sample(driver, title)
            await exercise(driver, window, sample, pointer=args.pointer, agent=args.agent)
    finally:
        driver.stop()
        if sample.returncode is None:
            sample.terminate()
        await sample.wait()


if __name__ == "__main__":
    asyncio.run(main())
