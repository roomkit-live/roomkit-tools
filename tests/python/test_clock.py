"""Deterministic time and calendar results across the Python/Rust boundary."""

import json
import unittest
from datetime import UTC, datetime

from roomkit_tools import (
    ConvertTime,
    ConvertTimeTool,
    CurrentTimeTool,
    DateInfoTool,
    GetCurrentTime,
    GetDateInfo,
    InvalidInputError,
)
from roomkit_tools.clock import SystemClock


class TestClock:
    def __init__(self) -> None:
        self.calls = 0

    def unix_timestamp(self) -> int:
        self.calls += 1
        return int(datetime(2026, 1, 1, 1, 30, tzinfo=UTC).timestamp())

    def timezone(self) -> str:
        return "America/Toronto"


class ClockTests(unittest.IsolatedAsyncioTestCase):
    async def test_shared_instant_across_places(self) -> None:
        clock = TestClock()
        tool = await CurrentTimeTool.create(backend=clock)
        result = await tool.get_current_time(compare=["Paris", "Tokyo", "Asia/Kathmandu"])
        self.assertEqual(clock.calls, 1)
        data = result["data"]
        self.assertEqual(data, json.loads(result["text"]))
        self.assertEqual(data["primary"]["time"], "20:30:00")
        self.assertEqual(data["compare"][0]["day_offset"], 1)
        self.assertEqual(data["compare"][1]["time"], "10:30:00")
        self.assertEqual(data["compare"][2]["utc_offset"], "+05:45")
        self.assertEqual(GetCurrentTime(tool).definition["name"], "get_current_time")

    async def test_date_uses_selected_zone(self) -> None:
        tool = DateInfoTool(backend=TestClock())
        self.assertEqual(GetDateInfo(tool).definition["name"], "get_date_info")
        local = (await tool.get_date_info())["data"]
        self.assertEqual((local["week_number"], local["week_year"]), (1, 2026))
        self.assertEqual(local["quarter"], 4)
        tomorrow = (await tool.get_date_info("tomorrow", timezone="Tokyo"))["data"]
        self.assertEqual(tomorrow["date"], "2026-01-02")
        with self.assertRaises(InvalidInputError):
            await tool.get_date_info("2026-02-29")

    async def test_conversion_and_dst_boundaries(self) -> None:
        tool = ConvertTimeTool(backend=TestClock())
        self.assertEqual(ConvertTime(tool).definition["name"], "convert_time")
        result = await tool.convert_time("14:00", "Montreal", "Paris", date="2026-03-10")
        self.assertEqual(result["data"]["destination"]["time"], "19:00:00")
        for time, day in [("02:10", "2026-03-08"), ("01:30", "2026-11-01")]:
            with self.assertRaises(InvalidInputError):
                await tool.convert_time(time, "America/Toronto", "UTC", date=day)

    async def test_no_clock_override_or_guessed_zone(self) -> None:
        tool = CurrentTimeTool(backend=SystemClock())
        for query in [{"backend": "test"}, {"timestamp": 0}, {"timezone": "Missing/City"}]:
            with self.assertRaises(InvalidInputError):
                await tool.call(query)
        result = await tool.get_current_time("UTC")
        self.assertEqual(result["data"]["primary"]["utc_offset"], "+00:00")


if __name__ == "__main__":
    unittest.main()
