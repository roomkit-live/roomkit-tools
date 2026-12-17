"""One local ScreenCaptureKit stream. Keep only the newest JPEG in memory."""

import asyncio
from pathlib import Path

from live_browser import Refused


class NativeScreen:
    def __init__(self):
        self.latest = None
        self.ready = asyncio.Event()

    async def __aenter__(self):
        self.process = await asyncio.create_subprocess_exec(
            "xcrun",
            "swift",
            str(Path(__file__).with_suffix(".swift")),
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            start_new_session=True,
        )
        self.reader = asyncio.create_task(self._read())
        try:
            await asyncio.wait_for(self.ready.wait(), 15)
            self.check()
        except BaseException as exc:
            await self.__aexit__(None, None, None)
            if isinstance(exc, TimeoutError):
                raise Refused("No display frame. Check macOS Screen Recording permission.") from exc
            raise
        return self

    async def _read(self):
        pipe = self.process.stdout
        try:
            while header := await pipe.readline():
                width, height, size = map(int, header.split())
                self.latest = (await pipe.readexactly(size), width, height)
                self.ready.set()
        finally:
            self.ready.set()

    def check(self):
        if self.reader.done():
            raise Refused("Screen sharing stopped. Check macOS Screen Recording permission.")

    def frame(self):
        self.check()
        return self.latest

    async def __aexit__(self, *exc):
        self.process.stdin.close()
        try:
            await asyncio.wait_for(self.process.wait(), 2)
        except TimeoutError:
            self.process.kill()
            await self.process.wait()
        await asyncio.gather(self.reader, return_exceptions=True)
        self.latest = None
