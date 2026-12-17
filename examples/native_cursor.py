"""Reusable host-side display of a NativeDriver's cursor telemetry on macOS."""

import asyncio
import json
from pathlib import Path


class NativeCursor:
    """Use as an async context manager around the tools sharing one driver."""

    def __init__(self, driver=None, *, visible=True):
        self.driver = driver
        self.sources = set()
        self.state = "connecting" if driver is None else None
        self.visible = visible
        self.last = None
        self.caption = None
        self.events = {}
        self.changed = asyncio.Event()
        self._process = None
        self._task = None

    def follow(self, driver):
        driver.cursor_events()
        self.sources.add(driver)

    def forget(self, driver):
        self.sources.discard(driver)

    def check(self):
        if self._task and self._task.done():
            self._task.result()
        if self._process and self._process.returncode is not None:
            raise RuntimeError("The cursor panel closed. Stopping voice control.")

    async def __aenter__(self):
        if self.driver is not None:
            self.follow(self.driver)
        if self.visible:
            self._process = await asyncio.create_subprocess_exec(
                "xcrun",
                "swift",
                str(Path(__file__).with_suffix(".swift")),
                stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.PIPE,
                # The parent owns Ctrl+C and closes the panel via EOF after teardown.
                start_new_session=True,
            )
            try:
                async with asyncio.timeout(15):
                    if await self._process.stdout.readline() != b"ready\n":
                        raise RuntimeError("The cursor panel did not start.")
            except BaseException:
                await self._close()
                raise
        self._task = asyncio.create_task(self._pump())
        return self

    async def _close(self):
        if self._process is not None:
            self._process.stdin.close()
            try:
                await asyncio.wait_for(self._process.wait(), 2)
            except TimeoutError:
                self._process.kill()
                await self._process.wait()

    async def __aexit__(self, exc_type, exc, traceback):
        try:
            if self._task:
                self._task.cancel()
                await asyncio.gather(self._task, return_exceptions=True)
                if not self._task.cancelled():
                    try:
                        self._task.result()
                    except (BrokenPipeError, ConnectionResetError):
                        if exc is None and self.state != "stopped":
                            raise
        finally:
            await self._close()

    async def _draw(self, event):
        if self.visible:
            self._process.stdin.write(json.dumps(event).encode() + b"\n")
            await self._process.stdin.drain()

    async def _pump(self):
        previous = None
        caption = None
        while True:
            if previous != self.state:
                previous = self.state
                await self._draw(
                    {"phase": "status", "action": previous, "window": 0, "frame": [0, 0, 0, 0]}
                )
            if self.caption != caption:
                caption = self.caption
                text, final = caption or ("", True)
                await self._draw(
                    {
                        "phase": "caption",
                        "action": "final" if final else "partial",
                        "text": text,
                        "window": 0,
                        "frame": [0, 0, 0, 0],
                    }
                )
            for driver in tuple(self.sources):
                for event in driver.cursor_events():
                    self.last = event
                    self.events[event["phase"]] = event
                    self.changed.set()
                    await self._draw(event)
            await asyncio.sleep(1 / 90 if self.sources else 1 / 30)

    async def verified(self):
        """Only the host that verified an effect may show the green confirmation."""
        if self.visible and self.last:
            await self._draw({**self.last, "phase": "verified", "point": None})
            await asyncio.sleep(0.65)
