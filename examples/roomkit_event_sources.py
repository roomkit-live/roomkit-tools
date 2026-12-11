"""Attach a native event stream to a RoomKit conversation. Runs with a mock agent."""

from __future__ import annotations

import asyncio
import tempfile
from pathlib import Path
from typing import Any

from roomkit import RoomKit
from roomkit.channels import AIChannel, WebSocketChannel
from roomkit.models import EventType, HookExecution, HookTrigger
from roomkit.models.enums import ChannelCategory
from roomkit.providers.ai.mock import MockAIProvider
from roomkit.sources import SourceDelivery
from roomkit_tools import FolderEventSource, reported_events


async def main() -> None:
    kit = RoomKit()
    provider = MockAIProvider(responses=["The file is ready."])
    kit.register_channel(AIChannel("ai", provider=provider))
    kit.register_channel(WebSocketChannel("chat"))
    await kit.create_room(room_id="work")
    await kit.attach_channel("work", "chat")
    await kit.attach_channel("work", "ai", category=ChannelCategory.INTELLIGENCE)
    replied = asyncio.Event()

    @kit.hook(HookTrigger.AFTER_BROADCAST, HookExecution.ASYNC)
    async def on_reply(event: Any, context: Any) -> None:
        if event.source.channel_id == "ai" and event.type == EventType.MESSAGE:
            replied.set()

    try:
        with tempfile.TemporaryDirectory() as directory:
            ready = asyncio.Event()

            async def open_files() -> FolderEventSource:
                files = await FolderEventSource.create(directory, poll_interval_ms=50)
                ready.set()
                return files

            source = reported_events("files", open_files)
            await kit.attach_source(
                "files", source, delivery=SourceDelivery(room_id="work", addressed_to=["ai"])
            )
            try:
                async with asyncio.timeout(10):
                    await ready.wait()
                    (Path(directory) / "example.txt").write_text("private contents")
                    await replied.wait()
                    timeline = await kit.store.list_events("work")
                    report = next(event for event in timeline if event.type == EventType.REPORT)
                    observation = report.metadata["observation"]
                    assert observation == {
                        "kind": "file_created",
                        "name": "example.txt",
                        "size_bytes": 16,
                    }
                    assert "example.txt" in str(provider.calls) and "private contents" not in str(
                        provider.calls
                    )
            finally:
                await kit.detach_source("files")
    finally:
        await kit.close()


if __name__ == "__main__":
    asyncio.run(main())
