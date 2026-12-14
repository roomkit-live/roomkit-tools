"""Weather backends are selected by the host, before any network I/O."""

import json
import unittest

from roomkit_tools import InvalidInputError, WeatherTool
from roomkit_tools.weather import OpenMeteo, OpenWeatherMap, WeatherBackend


class WeatherTests(unittest.IsolatedAsyncioTestCase):
    async def test_backend_instances_and_optional_city(self):
        for backend, name in (
            (OpenMeteo(), "open-meteo"),
            (OpenWeatherMap(api_key="host-secret"), "openweathermap"),
        ):
            self.assertIsInstance(backend, WeatherBackend)
            self.assertEqual(backend.name(), name)
            tool = await WeatherTool.create(backend=backend, default_location="Montréal")
            schema = tool.definition()
            self.assertEqual(schema["name"], "get_weather")
            self.assertEqual(
                set(schema["input_schema"]["properties"]), {"location", "language", "day_offset"}
            )
            self.assertNotIn("host-secret", json.dumps(schema) + repr(backend) + repr(tool))
            self.assertNotIn("Montréal", json.dumps(schema, ensure_ascii=False))
            with self.assertRaises(InvalidInputError):
                await backend.read(" ", "en")
            for arguments in (
                {"api_key": "override"},
                {"provider": "other"},
                {"backend": "other"},
                {"language": "fr_CA"},
                {"day_offset": 7},
                {"location": " "},
            ):
                with self.assertRaises(InvalidInputError):
                    await tool.call(arguments)

    async def test_missing_key_and_missing_location(self):
        with self.assertRaises(InvalidInputError):
            OpenWeatherMap(api_key="  ")
        with self.assertRaises(InvalidInputError):
            WeatherTool(backend=OpenMeteo(), default_location=" ")
        with self.assertRaises(InvalidInputError):
            await WeatherTool(backend=OpenMeteo()).get_weather()
        with self.assertRaises(TypeError):
            WeatherTool(provider="open-meteo")


if __name__ == "__main__":
    unittest.main()
