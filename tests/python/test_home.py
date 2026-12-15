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


class ControlTests(unittest.IsolatedAsyncioTestCase):
    async def test_named_switch_and_confirmed_observation(self):
        from roomkit_tools import ControlHomeDevice, HomeControlTool
        from roomkit_tools.home_control import HubitatControlBackend

        calls = []

        async def read(args):
            state = "off" if not calls else "on"
            calls.append(args)
            return json.dumps(
                {
                    "devices": [
                        {
                            "id": 45,
                            "displayName": "Desk",
                            "capabilities": ["Switch"],
                            "attributes": [{"name": "switch", "value": state}],
                        }
                    ]
                }
            )

        async def send(method, args):
            calls.append((method, args))

        client = SimpleNamespace(live_context=read, send=send)
        tool = HomeControlTool(backend=HubitatControlBackend(client))
        self.assertTrue(ControlHomeDevice(tool).definition["changes_state"])
        result = await tool.control_home_device("on", device="Desk", category="switch")
        self.assertEqual(calls[0], calls[2])
        self.assertEqual(calls[1], ("hubitat_turn_on", {"deviceId": 45}))
        self.assertEqual(len(calls), 3)
        self.assertTrue(result["data"]["confirmed"])
        self.assertNotIn("45", result["text"])
        for extra in (
            {"level": 100},
            {"deviceId": 45},
            {"category": "lock"},
            {"all_lights": True},
            {"method": "hubitat_unlock"},
        ):
            with self.assertRaises(InvalidInputError):
                await tool.call({"action": "on", "device": "Desk", **extra})
        self.assertEqual(len(calls), 3)

    async def test_injected_controller(self):
        from roomkit_tools import HomeControlTool
        from roomkit_tools.home_control import HomeChange

        class Other:
            def name(self):
                return "another"

            async def apply(self, **command):
                return HomeChange(
                    HomeSnapshot([{"label": command["device"], "state": "on (stale)"}], False), True
                )

        result = await HomeControlTool(backend=Other()).control_home_device("on", device="Desk")
        self.assertFalse(result["data"]["confirmed"])
        self.assertEqual(result["data"]["provider"], "another")

    async def test_delayed_reports_only_repeat_the_read(self):
        from unittest.mock import AsyncMock, call, patch

        from roomkit_tools.home_control import HubitatControlBackend

        def reading(state):
            return json.dumps(
                {
                    "devices": [
                        {
                            "id": 27,
                            "displayName": "Desk",
                            "capabilities": ["Light"],
                            "attributes": [{"name": "switch", "value": state}],
                        }
                    ]
                }
            )

        for final, confirmed in (("off", True), ("on", False)):
            states = ["on", "on", "on", final]
            if not confirmed:
                states.append("on")
            client = SimpleNamespace(
                live_context=AsyncMock(side_effect=[reading(s) for s in states]), send=AsyncMock()
            )
            with patch("roomkit_tools.home_control.asyncio.sleep", new_callable=AsyncMock) as sleep:
                result = await HubitatControlBackend(client).apply("off", device="Desk")
            client.send.assert_awaited_once_with("hubitat_turn_off", {"deviceId": 27})
            self.assertEqual(client.live_context.await_count, len(states))
            self.assertEqual(
                sleep.await_args_list, [call(0.25), call(0.5)] + ([] if confirmed else [call(1)])
            )
            self.assertEqual(result.confirmed, confirmed)
            self.assertEqual(result.snapshot.devices[0]["state"], final)


class LightingTests(unittest.IsolatedAsyncioTestCase):
    async def test_color_and_white_use_one_absolute_command_and_verify_active_mode(self):
        from roomkit_tools import HomeControlTool
        from roomkit_tools.home_control import HubitatControlBackend

        commands = []
        attributes = {
            "switch": "on",
            "level": 62,
            "hue": 0,
            "saturation": 100,
            "colorMode": "RGB",
            "colorTemperature": 3000,
        }

        async def read(args):
            self.assertTrue(set(attributes).issubset(args["attributeNames"]))
            row = dict(
                id=7,
                displayName="Desk lamp",
                capabilities=["Light", "SwitchLevel", "ColorControl", "ColorTemperature"],
                attributes=[
                    {
                        "name": key,
                        "value": str(value),
                        "unit": "°K" if key == "colorTemperature" else "",
                    }
                    for key, value in attributes.items()
                ],
            )
            return json.dumps({"devices": [row]})

        async def send(method, args):
            commands.append((method, args))
            attributes.update({k: v for k, v in args.items() if k in attributes})
            attributes["colorMode"] = "CT" if "colorTemperature" in args else "RGB"

        client = SimpleNamespace(live_context=read, send=send)
        tool = HomeControlTool(backend=HubitatControlBackend(client))
        result = await tool.control_home_device(
            "set_color", device="Desk lamp", hue=240, saturation=85, level=42
        )
        self.assertTrue(result["data"]["confirmed"])
        self.assertEqual(
            commands[0],
            ("hubitat_light_set", dict(deviceId=7, on=True, hue=67, saturation=85, level=42)),
        )
        light = result["data"]["devices"][0]["lighting"]
        self.assertEqual(light["mode"], "color")
        self.assertEqual(light["hue"], 241)
        self.assertTrue(light["tunable_white"])
        result = await tool.control_home_device("set_white", device="Desk lamp", kelvin=2700)
        self.assertEqual(
            commands[1], ("hubitat_light_set", dict(deviceId=7, on=True, colorTemperature=2700))
        )
        self.assertTrue(result["data"]["confirmed"])
        self.assertEqual(result["data"]["devices"][0]["lighting"]["mode"], "white")
        self.assertEqual(len(commands), 2)
        for args in (
            {"hue": 361},
            {"hue": 12, "saturation": 0},
            {"kelvin": 6600},
            {"hue": 0, "kelvin": 3200},
            {"hue": 0, "category": "switch"},
            {"level": 0, "hue": 0},
        ):
            with self.assertRaises(InvalidInputError):
                await tool.control_home_device(
                    "set_white" if "kelvin" in args else "set_color", device="Desk lamp", **args
                )
        self.assertEqual(len(commands), 2)
