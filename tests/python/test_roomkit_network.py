"""The RoomKit network adapters: the model reads the text, the host the data."""

import unittest

from roomkit.core.exceptions import ToolFailedError, ToolRefusedError, UnservedToolCallError
from roomkit_tools import (
    LocalNetwork,
    NetworkCheck,
    NetworkCheckTool,
    NetworkDevices,
    NetworkDevicesTool,
)
from test_network import LISTED, OneSpeaker


class NetworkAdapters(unittest.IsolatedAsyncioTestCase):
    async def test_the_model_reads_the_device_list_as_text(self) -> None:
        devices = NetworkDevices(NetworkDevicesTool(OneSpeaker()))
        self.assertEqual(devices.definition["name"], "network_devices")
        self.assertEqual(devices.definition["parameters"]["additionalProperties"], False)
        self.assertNotIn("changes_state", devices.definition)
        self.assertEqual(await devices.handler("network_devices", {}), LISTED["text"])
        with self.assertRaises(UnservedToolCallError):
            await devices.handler("network_check", {})

    async def test_refusals_and_failures_reach_roomkit_as_its_own(self) -> None:
        devices = NetworkDevices(NetworkDevicesTool(OneSpeaker()))
        with self.assertRaises(ToolRefusedError):
            await devices.handler("network_devices", {"subnet": "192.0.2.0/24"})
        check = NetworkCheck(NetworkCheckTool(OneSpeaker()))
        self.assertEqual(check.definition["name"], "network_check")
        with self.assertRaisesRegex(ToolFailedError, "does not support this action"):
            await check.handler("network_check", {})

    def test_an_adapter_takes_only_its_own_tool(self) -> None:
        with self.assertRaises(TypeError):
            NetworkCheck(NetworkDevicesTool(LocalNetwork()))


if __name__ == "__main__":
    unittest.main()
