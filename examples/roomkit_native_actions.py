"""Exercise RoomKit's native macOS actions in a temporary AppKit window."""

import argparse
import asyncio
import re
import sys
from pathlib import Path
from uuid import uuid4

from roomkit.core.exceptions import ToolRefusedError
from roomkit_tools import (
    ComputerAct,
    ComputerActTool,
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


async def exercise(driver, window_id, signals, *, pointer):
    # Only the host chooses the target. The RoomKit handler has no tool to rebind it.
    driver.enable_control(window_id)
    target = {"window_id": window_id}
    inspect = ComputerInspectWindowTool(driver)
    act = ComputerAct(ComputerActTool(driver))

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
        rows = re.findall(r'\[(\d+)\] AX\w+ "' + re.escape(name) + '"', tree)
        if len(rows) != 1:
            raise SystemExit(f"Could not identify {name!r} in the sample.")
        await send({"type": "click_element", "row": int(rows[0]), "name": name}, **options)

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
            async with asyncio.TaskGroup() as group:
                task = group.create_task(send(action))
                # Wait for the actual first drag event before testing cancellation.
                async with asyncio.timeout(5):
                    if await signals.readline() != b"dragging\n":
                        raise RuntimeError("The sample did not receive a drag.")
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


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--pointer", action="store_true", help="Also capture and test pointer input."
    )
    args = parser.parse_args()
    if sys.platform != "darwin":
        raise SystemExit("This example needs macOS and the Swift toolchain.")
    driver = NativeDriver()
    title = f"RoomKit actions {uuid4().hex}"
    sample = await asyncio.create_subprocess_exec(
        "xcrun",
        "swift",
        str(Path(__file__).with_name("native_actions.swift")),
        title,
        stdout=asyncio.subprocess.PIPE,
    )
    try:
        async with asyncio.timeout(60):
            if await sample.stdout.readline() != b"ready\n":
                raise SystemExit("Could not open the sample.")
            window = await select_sample(driver, title)
            await exercise(driver, window, sample.stdout, pointer=args.pointer)
    finally:
        driver.stop()
        if sample.returncode is None:
            sample.terminate()
        await sample.wait()


if __name__ == "__main__":
    asyncio.run(main())
