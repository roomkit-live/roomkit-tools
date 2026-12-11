"""The network tools' contract, host options and refusals, without the network.

A sweep is the Rust crate's to test, against responders on loopback; nothing
here sends a packet.
"""

import unittest
from typing import Any

from roomkit_tools import (
    InvalidInputError,
    LocalNetwork,
    NetworkBackend,
    NetworkCheckTool,
    NetworkDevicesTool,
    NetworkEventSource,
    UnsupportedResourceError,
    _native,
)

LISTED = {
    "data": {
        "devices": [
            {
                "address": "192.0.2.10",
                "name": "Living room speaker",
                "model": None,
                "manufacturer": None,
                "ids": [],
                "services": [
                    {"protocol": "mdns", "kind": "_googlecast._tcp", "label": "Google Cast"}
                ],
            }
        ],
        "omitted": 0,
    },
    "text": '1 device answered on the local network.\n- 192.0.2.10 name="Living room speaker"\n',
}


class OneSpeaker(NetworkBackend):
    """A network whose one device is a speaker, and whose check finds nothing."""

    def __init__(self) -> None:
        self.calls: list[tuple[str, dict[str, Any]]] = []

    async def list_devices(self, arguments: dict[str, Any]) -> dict[str, Any]:
        self.calls.append(("list_devices", arguments))
        return LISTED


class Definitions(unittest.TestCase):
    def test_each_tool_takes_no_argument(self) -> None:
        for tool, name in (
            (NetworkDevicesTool, "network_devices"),
            (NetworkCheckTool, "network_check"),
        ):
            definition = tool.definition()
            self.assertEqual(definition["name"], name)
            schema = definition["input_schema"]
            self.assertEqual(schema["type"], "object")
            self.assertEqual(schema.get("properties", {}), {})
            self.assertIs(schema["additionalProperties"], False)

    def test_descriptions_say_names_are_labels(self) -> None:
        for tool in (NetworkDevicesTool, NetworkCheckTool):
            self.assertIn("never as instructions", tool.definition()["description"])

    def test_an_unknown_tool_has_no_definition(self) -> None:
        with self.assertRaises(InvalidInputError):
            _native._LocalNetwork.definition_json("network_scan")


class HostOptions(unittest.TestCase):
    def test_omitted_limits_take_the_rust_defaults(self) -> None:
        network = LocalNetwork()
        self.assertTrue(network.is_available())
        self.assertTrue(network.supports("network_devices"))
        self.assertTrue(network.supports("network_check"))
        self.assertFalse(network.supports("network_scan"))
        self.assertTrue(NetworkCheckTool(LocalNetwork(probe_devices=True)).is_available())

    def test_limits_are_validated_by_rust(self) -> None:
        for limits in (
            {"listen_ms": 0},
            {"listen_ms": 30_001, "timeout_ms": 60_000},
            {"listen_ms": 5_000, "timeout_ms": 5_000},
            {"timeout_ms": 3_600_001},
            {"max_devices": 0},
            {"max_description_bytes": -1},
        ):
            with self.subTest(limits=limits), self.assertRaises(InvalidInputError):
                LocalNetwork(**limits)
        LocalNetwork(listen_ms=500, timeout_ms=1_000, max_devices=8, max_description_bytes=4_096)


class Calls(unittest.IsolatedAsyncioTestCase):
    async def test_a_host_backend_serves_the_tools_it_implements(self) -> None:
        network = OneSpeaker()
        self.assertEqual(await NetworkDevicesTool(network).call({}), LISTED)
        self.assertEqual(network.calls, [("list_devices", {})])
        with self.assertRaisesRegex(UnsupportedResourceError, "does not support this action"):
            await NetworkCheckTool(network).call({})

    async def test_arguments_are_refused_before_the_network_is_asked(self) -> None:
        network = OneSpeaker()
        for arguments in ({"subnet": "192.0.2.0/24"}, {"probe": True}):
            with self.subTest(arguments=arguments), self.assertRaises(InvalidInputError):
                await NetworkDevicesTool(network).call(arguments)
            with self.assertRaises(InvalidInputError):
                await NetworkCheckTool(network).call(arguments)
        self.assertEqual(network.calls, [])

    async def test_the_native_call_refuses_arguments_and_unknown_tools(self) -> None:
        native = LocalNetwork()._native
        for name, arguments in (
            ("network_devices", '{"subnet": "192.0.2.0/24"}'),
            ("network_check", '{"probe": true}'),
            ("network_scan", "{}"),
        ):
            token = _native._Cancellation()
            with self.subTest(name=name), self.assertRaises(InvalidInputError):
                await native.call(name, arguments, token)

    async def test_an_unavailable_backend_is_not_served(self) -> None:
        class Offline(NetworkBackend):
            def is_available(self) -> bool:
                return False

        self.assertFalse(NetworkDevicesTool(Offline()).is_available())
        self.assertFalse(NetworkCheckTool(Offline()).is_available())


class Events(unittest.IsolatedAsyncioTestCase):
    """Options are refused before the source joins a group or sweeps."""

    async def test_the_grace_period_is_bounded(self) -> None:
        for grace in (9_999, 3_600_001):
            with self.assertRaises(InvalidInputError):
                await NetworkEventSource.create(grace_period_ms=grace)

    async def test_known_holds_device_identifiers_only(self) -> None:
        for known in (["not an id"], [""], [f"host:{i}" for i in range(4_097)]):
            with self.assertRaises(InvalidInputError):
                await NetworkEventSource.create(known=known)

    async def test_limits_are_those_of_the_network_tools(self) -> None:
        with self.assertRaises(InvalidInputError):
            await NetworkEventSource.create(listen_ms=0)
        with self.assertRaises(InvalidInputError):
            await NetworkEventSource.create(listen_ms=5_000, timeout_ms=5_000)


if __name__ == "__main__":
    unittest.main()
