"""Calendar and reminder providers are injected by the host."""

import asyncio
import json
import sys
import unittest
from datetime import date, timedelta
from typing import Any

from roomkit_tools import (
    AgendaTool,
    GetAgenda,
    GetReminders,
    InvalidInputError,
    RemindersTool,
    UnsupportedResourceError,
)
from roomkit_tools.agenda import AppleCalendar, AppleReminders


class Calendar:
    def __init__(self) -> None:
        self.calls: list[str] = []
        self.rows: list[dict[str, Any]] = []

    def name(self) -> str:
        return "calendar-a"

    async def events(self, date: str) -> list[dict[str, Any]]:
        self.calls.append(date)
        return self.rows


class Reminders:
    def name(self) -> str:
        return "reminders-b"

    async def reminders(self, date: str | None) -> list[dict[str, Any]]:
        return [{"title": "Undated"}, {"title": "Due", "due": "2026-11-01T13:00"}]


class AgendaTests(unittest.IsolatedAsyncioTestCase):
    async def test_independent_providers(self) -> None:
        calendar = Calendar()
        agenda = await AgendaTool.create(backend=calendar)
        reminders = await RemindersTool.create(backend=Reminders())
        result = await agenda.get_agenda("tomorrow")
        self.assertEqual(calendar.calls, [str(date.today() + timedelta(days=1))])
        self.assertEqual(result["data"], json.loads(result["text"]))
        self.assertEqual(result["data"]["provider"], "calendar-a")
        self.assertEqual(result["data"]["events"], [])
        result = await reminders.get_reminders()
        self.assertEqual(result["data"]["provider"], "reminders-b")
        self.assertEqual(result["data"]["reminders"][1]["title"], "Undated")
        result = await reminders.get_reminders("2026-11-01")
        self.assertEqual(len(result["data"]["reminders"]), 1)
        self.assertEqual(result["data"]["reminders"][0]["title"], "Due")
        self.assertEqual(GetAgenda(agenda).definition["name"], "get_agenda")
        self.assertEqual(GetReminders(reminders).definition["name"], "get_reminders")

    async def test_model_cannot_select_a_provider(self) -> None:
        calendar = Calendar()
        tool = AgendaTool(backend=calendar)
        for args in [{"backend": "other"}, {"date": "2026-02-30"}, {"date": "all"}]:
            with self.assertRaises(InvalidInputError):
                await tool.call(args)
        self.assertEqual(calendar.calls, [])

    async def test_private_fields_rejected_and_long_lists_bounded(self) -> None:
        calendar = Calendar()
        tool = AgendaTool(backend=calendar)
        event = {"title": "Team", "start": "2026-01-01", "end": "2026-01-02"}
        calendar.rows = [dict(event, notes="hidden")]
        with self.assertRaises(UnsupportedResourceError):
            await tool.get_agenda("2026-01-01")
        calendar.rows = [event] * 19
        result = await tool.get_agenda("2026-01-01")
        self.assertTrue(result["data"]["truncated"])
        self.assertEqual(len(result["data"]["events"]), 18)

    async def test_cancellation(self) -> None:
        started = asyncio.Event()

        class BlockingCalendar(Calendar):
            async def events(self, date: str) -> list[dict[str, Any]]:
                started.set()
                await asyncio.Future()
                return []

        task = asyncio.create_task(AgendaTool(backend=BlockingCalendar()).get_agenda())
        await started.wait()
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await task

    def test_platform_detection_without_opening_a_store(self) -> None:
        for provider in (AppleCalendar(), AppleReminders()):
            self.assertEqual(provider.is_available(), sys.platform == "darwin")


if __name__ == "__main__":
    unittest.main()
