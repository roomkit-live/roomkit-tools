"""Observe a single macOS window with a scripted RoomKit agent, entirely locally."""

import argparse
import asyncio
import sys
from pathlib import Path
from uuid import uuid4

from roomkit import Agent, ChannelCategory, InboundMessage, RoomKit, TextContent, WebSocketChannel
from roomkit.providers.ai import (
    AIImagePart,
    AIResponse,
    AIToolCall,
    AIToolResultPart,
    MockAIProvider,
)
from roomkit_tools import (
    ComputerInspectWindow,
    ComputerInspectWindowTool,
    ComputerListWindowsTool,
    NativeDriver,
)


class Reader(MockAIProvider):
    @property
    def supports_vision(self):
        return True


async def observe(title, screenshot, *, wait_for_sample):
    desktop = NativeDriver()
    listing = ComputerListWindowsTool(desktop)
    # The app can be ready one compositor update before its window is visible.
    deadline = asyncio.get_running_loop().time() + 4
    while True:
        data = (await listing.call({}))["data"]
        windows = [w for w in data["windows"] if w["title"] == title]
        if data["truncated"] or len(windows) > 1:
            raise SystemExit("Cannot identify a unique window.")
        if windows:
            break
        if not wait_for_sample or asyncio.get_running_loop().time() >= deadline:
            raise SystemExit("Check window visibility, exact title and Screen Recording access.")
        await asyncio.sleep(0.05)
    # The list of other windows stays with the host. The scripted model sees one handle.
    arguments = {"window_id": windows[0]["window_id"], "include_screenshot": screenshot}
    call = AIToolCall(id="inspect", name="computer_inspect_window", arguments=arguments)
    provider = Reader(
        ai_responses=[
            AIResponse(content="", finish_reason="tool_calls", tool_calls=[call]),
            AIResponse(content="Inspection finished."),
        ]
    )
    async with RoomKit() as kit:
        kit.register_channel(WebSocketChannel("chat"))
        kit.register_channel(
            Agent(
                "reader",
                provider=provider,
                tools=[ComputerInspectWindow(ComputerInspectWindowTool(desktop))],
            )
        )
        await kit.create_room(room_id="demo")
        await kit.attach_channel("demo", "chat")
        await kit.attach_channel("demo", "reader", category=ChannelCategory.INTELLIGENCE)
        await kit.process_inbound(
            InboundMessage(
                channel_id="chat",
                sender_id="user",
                content=TextContent(body="Read the selected window."),
            ),
            room_id="demo",
        )
        if len(provider.calls) != 2:
            raise SystemExit("The agent did not receive one observation.")
        (part,) = [
            p
            for msg in provider.calls[-1].messages
            if isinstance(msg.content, list)
            for p in msg.content
            if isinstance(p, AIToolResultPart)
        ]
        if part.is_error:
            raise SystemExit(str(part.result))
        if screenshot:
            text, image = part.result
            assert isinstance(image, AIImagePart) and image.url.startswith("data:image/png;base64,")
            print("The agent received a separate window PNG.")
            return text.text
        assert isinstance(part.result, str)
        return part.result


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--demo", action="store_true", help="Open a temporary sample with Swift.")
    mode.add_argument("--title", help="Exact, unique title of a visible window.")
    parser.add_argument("--screenshot", action="store_true", help="Include unredacted pixels.")
    args = parser.parse_args()
    if sys.platform != "darwin":
        raise SystemExit("This example needs macOS.")
    if args.title is not None and not args.title.strip():
        parser.error("Use a non-empty title.")
    title = args.title or f"RoomKit test {uuid4().hex}"
    sample = None
    try:
        async with asyncio.timeout(60):
            if args.demo:
                sample = await asyncio.create_subprocess_exec(
                    "xcrun",
                    "swift",
                    str(Path(__file__).with_name("native_window.swift")),
                    title,
                    stdout=asyncio.subprocess.PIPE,
                )
                if await sample.stdout.readline() != b"ready\n":
                    raise SystemExit("Could not start the sample window.")
            text = await observe(title, args.screenshot, wait_for_sample=args.demo)
            if args.demo:
                assert "6 × 7 = 42" in text and "Check result" in text
                assert "fixture-secret" not in text and "fixture-hidden-label" not in text
            print("What the scripted agent received")
            print(text)
    finally:
        if sample is not None and sample.returncode is None:
            sample.terminate()
            await sample.wait()


if __name__ == "__main__":
    asyncio.run(main())
