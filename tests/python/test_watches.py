"""Watch proposals are read-only until approved by the host."""

import asyncio
import unittest
from unittest.mock import AsyncMock, Mock

from roomkit_tools import InvalidInputError, ManageWatches, WatchTool
from roomkit_tools.watches import MemoryWatchStore, TwelveDataWatch, WeatherWatch, WebWatch

CREATE = dict(
    action="create",
    title="Sample quote",
    resource="EXAMPLE",
    measure="last",
    reading_unit="USD",
    comparison="changed",
    threshold=12.5,
)


class Watches(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.backend = Mock()
        self.backend.name.return_value = "quotes"
        self.backend.read = AsyncMock()
        self.store = MemoryWatchStore()
        self.tool = WatchTool(backend=self.backend, store=self.store)

    async def plan(self, action, **kwargs):
        return (await self.tool.manage_watches(action, watch_id="one", **kwargs))["data"]

    async def test_review_history_and_terminal_state(self):
        self.assertEqual(ManageWatches(self.tool).definition["name"], "manage_watches")
        change = (await self.tool.call(CREATE))["data"]
        self.assertTrue(change["approval_required"])
        self.assertFalse(self.store.entries())
        self.backend.read.assert_not_called()
        self.tool.commit(change, "one")
        self.backend.read.side_effect = [None, TimeoutError(), 12.5, 13]
        for expected in [None, None, 12.5, 13]:
            snapshot = self.store.entries()[0]
            saved = await self.tool.check(snapshot)
            self.assertEqual(saved["value"], expected)
            self.assertIsNone(await self.tool.check(snapshot))
        self.assertEqual(saved["state"], "matched")
        self.assertIsNone(saved["due"])
        self.assertEqual(len((await self.plan("history"))["watches"][0]["history"]), 4)
        self.assertNotIn("history", (await self.plan("status"))["watches"][0])
        with self.assertRaises(InvalidInputError):
            await self.tool.check(saved)
        self.assertEqual(self.backend.read.await_count, 4)

    async def test_stale_change_pinned_source_and_cancellation(self):
        self.tool.commit((await self.tool.call(CREATE))["data"], "one")
        stale = await self.plan("remove")
        self.tool.commit(await self.plan("pause"), "one")
        with self.assertRaises(InvalidInputError):
            self.tool.commit(stale, "one")
        self.tool.commit(await self.plan("update", every_minutes=60, threshold=13), "one")
        self.tool.commit(await self.plan("resume"), "one")
        snapshot = self.store.entries()[0]
        self.assertEqual(snapshot["proposal"]["every_minutes"], 60)
        self.assertEqual(snapshot["watch_id"], "one")
        other = WatchTool(backend=WebWatch(extractor=Mock()), store=self.store)
        self.assertFalse((await other.manage_watches("list"))["data"]["watches"])
        with self.assertRaises(InvalidInputError):
            await other.check(snapshot)
        self.backend.read.side_effect = asyncio.CancelledError
        with self.assertRaises(asyncio.CancelledError):
            await self.tool.check(snapshot)
        self.assertEqual(self.store.entries(), [snapshot])
        self.tool.commit(await self.plan("remove"), "one")
        self.assertFalse(self.store.entries())

    async def test_strict_requests(self):
        for fields in [
            dict(backend="untrusted"),
            dict(approved=True),
            dict(duration_days=0),
            dict(every_minutes=10081),
            dict(comparison="run"),
            dict(action="commit"),
        ]:
            with self.assertRaises(InvalidInputError):
                await self.tool.call(CREATE | fields)

    async def test_stock_price_is_bound_to_one_listing_and_currency(self):
        with self.assertRaises(InvalidInputError):
            TwelveDataWatch(api_key="")
        source = TwelveDataWatch(api_key="host-key")
        self.assertEqual(source.name(), "stock:twelve-data")
        self.assertNotIn("host-key", repr(source))
        tool = WatchTool(backend=source, store=self.store)
        args = dict(CREATE, resource="ABC:NASDAQ", measure="price")
        for fields in [
            dict(resource="ABC"),
            dict(resource="ABC:NASDAQ,XYZ"),
            dict(resource="ABC:NASDAQ?field=key"),
            dict(measure="volume"),
            dict(threshold=-4.0),
            dict(reading_unit="$"),
            dict(api_key="model"),
        ]:
            with self.assertRaises(InvalidInputError):
                await tool.call(args | fields)
        with self.assertRaises(InvalidInputError):
            await source.read("ABC", "price", "USD")
        result = (await tool.call(args))["data"]
        self.assertNotIn("host-key", str(result))
        self.assertTrue(result["approval_required"])
        self.assertFalse(self.store.entries())
        tool.commit(result, "one")
        self.backend.name.return_value = source.name()
        self.backend.read.side_effect = [None, 25.50]
        first = await self.tool.check(self.store.entries()[0])
        self.assertEqual(first["problem"], "No recent session quote")
        self.assertEqual(first["state"], "active")
        matched = await self.tool.check(first)
        self.assertEqual(matched["state"], "matched")
        self.assertEqual(matched["value"], 25.50)

    async def test_weather_has_no_unit_fallback(self):
        backend = Mock()
        backend.name.return_value = "station"
        backend.read = AsyncMock(return_value={"temperature_c": -5.0})
        weather = WeatherWatch(backend=backend)
        self.assertEqual(weather.name(), "weather:station")
        self.assertEqual(await weather.read("City", "temperature_c", "°C"), -5)
        self.assertIsNone(await weather.read("City", "temperature_c", "F"))
        self.assertIsNone(await weather.read("City", "wind_kph", "km/h"))


if __name__ == "__main__":
    unittest.main()
