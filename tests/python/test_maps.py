"""The host selects the provider. Invalid requests never reach the network."""

import json
import unittest

from roomkit_tools import InvalidInputError, RouteTool
from roomkit_tools.maps import GraphHopper, Osrm, RouteBackend
from roomkit_tools.roomkit import GetRoute


class MapsTests(unittest.IsolatedAsyncioTestCase):
    async def test_provider_configuration_and_input_contract(self):
        for backend, name in (
            (Osrm(), "osrm"),
            (GraphHopper(api_key="host-secret"), "graphhopper"),
        ):
            self.assertIsInstance(backend, RouteBackend)
            self.assertEqual(backend.name(), name)
            tool = await RouteTool.create(backend=backend)
            definition = GetRoute(tool).definition
            self.assertEqual(definition["name"], "get_route")
            self.assertEqual(
                set(definition["parameters"]["properties"]), {"origin", "destination", "mode"}
            )
            self.assertNotIn("host-secret", json.dumps(definition) + repr(tool) + repr(backend))
            for extra in (
                {"provider": "x"},
                {"api_key": "x"},
                {"url": "x"},
                {"mode": "flight"},
                {"origin": " "},
                {"destination": "x" * 161},
            ):
                with self.assertRaises(InvalidInputError):
                    await tool.call({"origin": "A", "destination": "B", **extra})
            with self.assertRaises(InvalidInputError):
                await backend.route("A", "B", "train")
            with self.assertRaises(InvalidInputError):
                await tool.get_route("A", "a")
        with self.assertRaises(InvalidInputError):
            GraphHopper(api_key=" ")
