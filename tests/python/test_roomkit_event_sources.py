"""Lifecycle, filtering and delivery of native observations through RoomKit."""

import asyncio
import json
import unittest
from datetime import UTC, datetime, timedelta
from unittest.mock import AsyncMock

from roomkit import models
from roomkit.sources import SourceStatus
from roomkit_tools import Schedule, ScheduleEventSource, reported_events

_TERMINAL = {"kind": "keyboard_activity", "application": "com.apple.Terminal", "domain": None}
_CHROME = {"kind": "foreground_changed", "application": "com.google.Chrome", "domain": "google.com"}


class _Stream:
    def __init__(self, *events):
        self.events = events
        self.closes = 0
        self.closed = asyncio.Event()

    async def __aiter__(self):
        for event in self.events:
            yield event

    def close(self):
        self.closes += 1
        self.closed.set()


@unittest.skipUnless(hasattr(models, "EventReport"), "requires RoomKit's event-report protocol")
class ReportedEventsTests(unittest.IsolatedAsyncioTestCase):
    async def test_schedule_reports_once_then_ends_and_reopening_does_not_replay(self):
        due = datetime.now(UTC) + timedelta(milliseconds=350)
        schedule = Schedule(once=due.isoformat())
        source = reported_events("reminder", lambda: ScheduleEventSource(schedule))
        emit = AsyncMock()
        await asyncio.wait_for(source.start(emit), 3)
        self.assertEqual(source.status, SourceStatus.STOPPED)
        await asyncio.wait_for(source.start(emit), 1)
        emit.assert_awaited_once()
        message = emit.await_args.args[0]
        self.assertEqual(message.report.source, "reminder")
        self.assertEqual(message.report.kind, "schedule_due")
        self.assertEqual(
            datetime.fromisoformat(message.metadata["observation"]["scheduled_at"]), due
        )

    async def test_default_reports_preserve_only_the_observation(self):
        stream = _Stream(_TERMINAL, _CHROME)
        source = reported_events("computer", lambda: stream)
        emit = AsyncMock()
        await source.start(emit)
        self.assertEqual(source.status, SourceStatus.STOPPED)
        self.assertEqual(stream.closes, 1)
        for call, expected in zip(emit.await_args_list, [_TERMINAL, _CHROME], strict=True):
            message = call.args[0]
            self.assertEqual(
                message.report, models.EventReport(source="computer", kind=expected["kind"])
            )
            self.assertEqual(json.loads(message.content.body), expected)
            self.assertEqual(message.metadata, {"observation": expected})
        self.assertEqual((await source.healthcheck()).messages_received, 2)

    async def test_host_can_discard_an_event_or_supply_a_report_before_delivery(self):
        from roomkit import RoomKit
        from roomkit.channels import WebSocketChannel
        from roomkit.sources import SourceDelivery

        async def choose(event):
            if event["kind"] == "keyboard_activity":
                return None
            return models.InboundMessage(
                channel_id="computer",
                sender_id="computer",
                content=models.TextContent(body="Approved site changed."),
                report=models.EventReport(source="computer", kind="site_changed", priority="low"),
            )

        stream = _Stream(_TERMINAL, _CHROME)
        source = reported_events("computer", lambda: stream, to_message=choose)
        kit = RoomKit()
        self.addAsyncCleanup(kit.close)
        kit.register_channel(WebSocketChannel("chat"))
        await kit.create_room(room_id="work")
        await kit.attach_channel("work", "chat")
        await kit.attach_source(
            "computer",
            source,
            auto_restart=False,
            delivery=SourceDelivery(room_id="work", silent=True),
        )
        await asyncio.wait_for(stream.closed.wait(), 2)
        history = await kit.store.list_events("work")
        reports = [event for event in history if event.type == models.EventType.REPORT]
        self.assertEqual(len(reports), 1)
        self.assertEqual(reports[0].content.body, "Approved site changed.")
        for event in history:
            self.assertNotIn("keyboard_activity", event.model_dump_json())
            self.assertNotIn("google.com", event.model_dump_json())
        self.assertEqual((await source.healthcheck()).messages_received, 1)

    async def test_stop_during_open_and_restart_creates_a_fresh_stream(self):
        opening = asyncio.Event()
        resume = asyncio.Event()
        streams = []

        async def open_events():
            stream = _Stream(_CHROME)
            streams.append(stream)
            opening.set()
            await resume.wait()
            return stream

        emit = AsyncMock()
        source = reported_events("computer", open_events)
        run = asyncio.create_task(source.start(emit))
        await asyncio.wait_for(opening.wait(), 2)
        with self.assertRaisesRegex(RuntimeError, "active run"):
            await source.start(emit)
        await source.stop()
        resume.set()
        await asyncio.wait_for(run, 2)
        emit.assert_not_awaited()
        await source.start(emit)
        emit.assert_awaited_once()
        self.assertEqual([s.closes for s in streams], [1, 1])

    async def test_stop_during_mapping_discards_the_in_flight_observation(self):
        mapping = asyncio.Event()
        resume = asyncio.Event()

        async def choose(_):
            mapping.set()
            await resume.wait()
            return models.InboundMessage(
                channel_id="computer",
                sender_id="computer",
                content=models.TextContent(body="old"),
                report=models.EventReport(source="computer"),
            )

        stream = _Stream(_TERMINAL)
        emit = AsyncMock()
        source = reported_events("computer", lambda: stream, to_message=choose)
        run = asyncio.create_task(source.start(emit))
        await asyncio.wait_for(mapping.wait(), 2)
        await source.stop()
        resume.set()
        await asyncio.wait_for(run, 2)
        emit.assert_not_awaited()
        self.assertEqual(stream.closes, 1)

    async def test_a_message_without_a_report_cannot_be_forwarded_as_user_input(self):
        stream = _Stream(_TERMINAL)
        plain = models.InboundMessage(
            channel_id="computer",
            sender_id="computer",
            content=models.TextContent(body="text"),
        )
        source = reported_events("computer", lambda: stream, to_message=lambda _: plain)
        emit = AsyncMock()
        with self.assertRaisesRegex(TypeError, "with a report"):
            await source.start(emit)
        emit.assert_not_awaited()
        self.assertEqual(stream.closes, 1)


@unittest.skipIf(hasattr(models, "EventReport"), "tests compatibility with older RoomKit")
class OlderRoomKitTests(unittest.TestCase):
    def test_only_creating_the_adapter_requires_event_report_support(self):
        with self.assertRaisesRegex(ImportError, "RoomKit Python 0.121"):
            reported_events("computer", _Stream)
