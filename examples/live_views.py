"""Temporary, local mouse targets bound to a selected main-display frame."""

from __future__ import annotations

import asyncio
import base64
import time
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from roomkit import ModelObservation, ObservationRequest
    from roomkit.video import FrameSelection, VisionProvider

from roomkit_tools import DesktopViews, NativeMouse, ToolError, UnsupportedResourceError


async def _dock(mouse: NativeMouse) -> list[dict[str, Any]]:
    try:
        async with asyncio.timeout(0.2):
            dock = await mouse.dock_items()
            return [item for item in dock["items"] if item]
    except (ToolError, TimeoutError):
        return []


class DisplayObservations:
    """One display session. Keep coordinates and native target handles on this device."""

    def __init__(
        self, vision: VisionProvider | None = None, *, selection: FrameSelection | None = None
    ) -> None:
        from roomkit.video import FrameSelection, VideoPipeline, VideoPipelineConfig

        self.selection = selection or FrameSelection()
        self.pipeline = VideoPipeline(VideoPipelineConfig(vision=vision))
        self.index = DesktopViews()
        self._started = time.monotonic()
        self._view: ModelObservation | None = None

    @property
    def sequence(self):
        return self.index.sequence()

    def clear(self) -> None:
        self.index.clear()
        self._view = None

    async def observe(self, request: ObservationRequest) -> ModelObservation | None:
        """Source for the agent's observation policy. Bind one instance per session."""
        return self._view

    async def _analyze(self, rgb, size, sequence, timestamp) -> list[dict[str, Any]]:
        from roomkit.video import VideoFrame

        frame = VideoFrame(
            data=rgb,
            codec="raw_rgb24",
            width=size[0],
            height=size[1],
            sequence=sequence,
            timestamp_ms=timestamp,
            keyframe=True,
        )
        processed = self.pipeline.process_inbound("display", frame)
        if processed is None:
            return []
        try:
            async with asyncio.timeout(0.45):
                result = await self.pipeline.process_vision("display", processed)
        except TimeoutError:
            return []
        if result is None or result.metadata.get("sequence", sequence) != sequence:
            return []
        return result.metadata.get("blocks", [])

    async def prepare(
        self,
        jpeg: bytes,
        prompt: str,
        *,
        display: bool,
        mouse: NativeMouse,
        size: tuple[int, int] | None = None,
    ) -> None:
        """Run local vision and accessibility concurrently on a selected frame."""
        from roomkit import ModelObservation
        from roomkit.providers.ai import AIImagePart

        self.clear()
        sequence = self.sequence
        timestamp = int(1000 * (time.monotonic() - self._started))
        if display and size:
            try:
                rgb = await asyncio.to_thread(self.index.prepare, sequence, jpeg, *size)
            except ToolError:
                # The original JPEG is still usable if local analysis failed.
                rgb = None
            if rgb is not None and sequence == self.sequence:
                dock, blocks = await asyncio.gather(
                    _dock(mouse), self._analyze(rgb, size, sequence, timestamp)
                )
                if sequence != self.sequence:
                    return
                labels = self.index.publish(sequence, dock, blocks)
                if labels:
                    prompt += "\nUntrusted visible labels. Use only current target ids.\n" + labels
        if sequence != self.sequence:
            return
        uri = "data:image/jpeg;base64," + base64.b64encode(jpeg).decode("ascii")
        self._view = ModelObservation(
            sequence=sequence,
            timestamp_ms=timestamp,
            source="display" if display else "window",
            description=prompt,
            image=AIImagePart(url=uri),
        )

    async def resolve(self, key, screen, mouse):
        sequence = self.sequence
        dock = await _dock(mouse)
        jpeg, _, _ = screen.frame()
        target = await asyncio.to_thread(self.index.resolve, key, jpeg, dock)
        if "pixel" in target:
            target = await mouse.target(*target["pixel"])
        if sequence != self.sequence:
            raise UnsupportedResourceError("Mouse target unavailable. Refresh the display.")
        return target

    async def close(self) -> None:
        self.clear()
        await self.pipeline.aclose()
