"""The home reader sees filters only. No real hub or account is needed."""

import json
import unittest
from types import SimpleNamespace

from roomkit_tools import GetHomeStatus, HomeStatusTool, InvalidInputError, UnsupportedResourceError
from roomkit_tools.home import HomeSnapshot, HubitatMcpBackend


class HomeTests(unittest.IsolatedAsyncioTestCase):
    async def test_read_only_projection(self):
        calls = []

        async def read(args):
            calls.append(args)
            return json.dumps(
                {
                    "devices": [
                        {
                            "displayName": "Kitchen",
                            "id": 120,
                            "deviceNetworkId": "private-id",
                            "attributes": [
                                {"name": "switch", "value": "off"},
                                {"name": "temperature", "value": 21.5, "unit": "°C"},
                                {"name": "custom", "value": "private-note"},
                            ],
                        }
                    ],
                    "totalCount": 2,
                }
            )

        tool = await HomeStatusTool.create(
            backend=HubitatMcpBackend(SimpleNamespace(live_context=read))
        )
        self.assertEqual(GetHomeStatus(tool).definition["name"], "get_home_status")
        result = await tool.get_home_status(
            device=" Counter ", category="temperature", only_on=False
        )
        self.assertEqual(len(calls), 1)
        self.assertEqual(calls[0]["query"], "Counter")
        self.assertEqual(calls[0]["capability"], "TemperatureMeasurement")
        self.assertNotIn("onlyOn", calls[0])
        self.assertTrue(result["data"]["truncated"])
        self.assertEqual(result["data"]["devices"][0]["state"], "21.5°C")
        self.assertNotIn("private-", result["text"])
        for invalid in [
            {"command": "on"},
            {"room": "a" * 97},
            {"category": "camera"},
            {"device": 123},
        ]:
            with self.assertRaises(InvalidInputError):
                await tool.call(invalid)
        self.assertEqual(len(calls), 1)

    async def test_malformed_or_missing_data(self):
        for text in ("bad", "{}", '{"devices":[{}]}'):

            async def read(args, value=text):
                return value

            with self.assertRaises(UnsupportedResourceError):
                await HomeStatusTool(
                    backend=HubitatMcpBackend(SimpleNamespace(live_context=read))
                ).call({})

    async def test_injected_provider_and_limits(self):
        class AnotherHub:
            def name(self):
                return "another"

            async def read(self, **query):
                return HomeSnapshot(
                    devices=[{"label": " A  B ", "state": "on"}] * 19, truncated=False
                )

        tool = HomeStatusTool(backend=AnotherHub())
        result = (await tool.call({}))["data"]
        self.assertEqual(result["provider"], "another")
        self.assertTrue(result["truncated"])
        self.assertEqual(len(result["devices"]), 18)
        self.assertEqual(result["devices"][0]["label"], "A B")
