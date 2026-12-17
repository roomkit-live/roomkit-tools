"""Connect demo telemetry and RoomKit session events to the native panel."""

import asyncio

from roomkit_tools import CursorStatus, ToolError
from roomkit_tools import NativeCursor as Panel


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
        self._panel = Panel()
        self._task = None

    def update(self, status: CursorStatus, text: str | None = None, *, final: bool = True):
        """Show an agent event and optional caption without changing pointer focus."""
        self.state = status.value
        if text is not None:
            self.caption = (text, final) if text else None

    def follow(self, driver):
        driver.cursor_events()
        self.sources.add(driver)

    def forget(self, driver):
        self.sources.discard(driver)

    def check(self):
        if self._task and self._task.done():
            self._task.result()
        if self.visible:
            try:
                self._panel.check()
            except ToolError as exc:
                raise RuntimeError("The cursor panel closed. Stopping voice control.") from exc

    async def __aenter__(self):
        if self.driver is not None:
            self.follow(self.driver)
        if self.visible:
            await self._panel.start()
        self._task = asyncio.create_task(self._pump())
        return self

    async def __aexit__(self, exc_type, exc, traceback):
        try:
            if self._task:
                self._task.cancel()
                await asyncio.gather(self._task, return_exceptions=True)
                if not self._task.cancelled():
                    try:
                        self._task.result()
                    except (BrokenPipeError, ConnectionResetError, ToolError):
                        if exc is None and self.state != "stopped":
                            raise
        finally:
            if self.visible:
                await self._panel.close()

    async def _draw(self, event):
        if self.visible:
            await self._panel.draw(event)

    async def _status(self, status, text, complete):
        if self.visible:
            await self._panel.update(status, text, complete)

    async def _pump(self):
        previous = None
        caption = None
        while True:
            if previous != self.state or self.caption != caption:
                previous = self.state
                text, complete = (
                    (self.caption or ("", True)) if self.caption != caption else (None, True)
                )
                caption = self.caption
                if previous is not None:
                    await self._status(CursorStatus(previous), text, complete)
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
