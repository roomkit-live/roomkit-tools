"""Exercise local pixel and accessibility targets without sending input to the OS."""

import asyncio
import io
import sys
import unittest
from pathlib import Path
from unittest.mock import AsyncMock, Mock, patch

from PIL import Image, ImageDraw
from roomkit import ObservationRequest
from roomkit.video import VisionResult
from roomkit_tools import CursorStatus, NativeScreen, UnsupportedResourceError

EXAMPLES = Path(__file__).resolve().parents[2] / "examples"
with patch.object(sys, "path", [str(EXAMPLES), *sys.path]):
    from live_views import DisplayObservations
    from native_cursor import NativeCursor


def frame(offset=0):
    image = Image.new("RGB", (128, 80), "white")
    ImageDraw.Draw(image).rectangle([8 + offset, 10, 48 + offset, 20], fill="black")
    buffer = io.BytesIO()
    image.save(buffer, "JPEG")
    return buffer.getvalue(), *image.size


class Views(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.image = frame()
        self.screen = Mock()
        self.screen.frame.return_value = self.image
        self.mouse = Mock()
        self.mouse.dock_items = AsyncMock(
            return_value={"items": [None, {"application": "Finder", "target_id": "local-id"}]}
        )
        self.mouse.target = AsyncMock(return_value={"target_id": "native", "application": "Finder"})
        self.vision = AsyncMock()
        self.vision.analyze_frame.return_value = VisionResult(
            description="", metadata={"blocks": [{"text": "RBC", "rect": [8, 10, 40, 10]}]}
        )
        self.views = DisplayObservations(self.vision)
        self.addAsyncCleanup(self.views.close)
        await self.prepare()

    async def prepare(self):
        await self.views.prepare(
            self.image[0], "screen", display=True, mouse=self.mouse, size=self.image[1:]
        )

    async def resolve(self, key):
        return await self.views.resolve(key, self.screen, self.mouse)

    async def test_ids_bind_both_sources_and_keep_coordinates_local(self):
        view = await self.views.observe(ObservationRequest("a", "b", None, (), False))
        self.assertIn('[1.1] Dock "Finder"', view.description)
        self.assertIn('[1.2] "RBC"', view.description)
        self.assertNotIn("local-id", view.description)
        self.assertNotIn("rect", view.description)
        self.assertEqual((await self.resolve("1.1"))["target_id"], "local-id")
        resolved = await self.resolve("1.2")
        self.assertEqual(resolved["target_id"], "native")
        self.assertNotIn("screen_pixel", resolved)
        self.mouse.target.assert_awaited_once_with(28, 15, 128, 80)
        self.assertEqual(self.vision.analyze_frame.await_args.args[0].sequence, 1)
        await self.prepare()
        with self.assertRaises(UnsupportedResourceError):
            await self.resolve("1.2")

    async def test_moved_text_and_changed_dock_never_resolve(self):
        self.screen.frame.return_value = frame(60)
        self.mouse.dock_items.return_value = {"items": []}
        for target in ("1.1", "1.2", "0.2"):
            with self.assertRaises(UnsupportedResourceError):
                await self.resolve(target)
        self.mouse.target.assert_not_awaited()

    async def test_late_vision_result_cannot_revive_targets(self):
        start, end = asyncio.Event(), asyncio.Event()

        async def slow(frame):
            start.set()
            await end.wait()
            return VisionResult(description="")

        self.vision.analyze_frame.side_effect = slow
        task = asyncio.create_task(self.prepare())
        await asyncio.wait_for(start.wait(), 1)
        self.views.clear()
        end.set()
        await task
        self.assertIsNone(await self.views.observe(ObservationRequest("a", "b", 1, (), True)))

    async def test_closed_native_stream_has_no_frame(self):
        screen = NativeScreen()
        self.assertEqual(screen.sequence(), 0)
        with self.assertRaises(UnsupportedResourceError):
            await screen.fresh_frame(0)
        await screen.close()
        with self.assertRaises(UnsupportedResourceError):
            screen.frame()

    async def test_feedback_uses_the_native_overlay(self):
        cursor = NativeCursor(visible=False)
        cursor.update(CursorStatus.Transcribing, "RBC", final=False)
        self.assertEqual((cursor.state, cursor.caption), ("transcribing", ("RBC", False)))
