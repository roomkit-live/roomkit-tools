"""Map the demo session lifecycle onto the Rust display stream."""

from live_browser import Refused
from roomkit_tools import NativeScreen as Capture
from roomkit_tools import ToolError


class NativeScreen:
    def __init__(self):
        self._capture = Capture()

    async def __aenter__(self):
        try:
            await self._capture.start()
        except ToolError as exc:
            raise Refused(str(exc)) from exc
        return self

    @property
    def sequence(self):
        return self._capture.sequence()

    def check(self):
        try:
            self._capture.check()
        except ToolError as exc:
            raise Refused(str(exc)) from exc

    def frame(self):
        try:
            return self._capture.frame()
        except ToolError as exc:
            raise Refused(str(exc)) from exc

    async def fresh_frame(self, after):
        return await self._capture.fresh_frame(after)

    async def __aexit__(self, *exc):
        await self._capture.close()
