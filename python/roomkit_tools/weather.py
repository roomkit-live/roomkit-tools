"""Direct, cached current weather and forecasts."""

from __future__ import annotations

import json
from typing import Any, Self

from . import _native


class WeatherBackend:
    """Base for packaged weather services implemented in Rust."""

    _native: _native._WeatherBackend

    def name(self) -> str:
        """Stable service identifier."""
        return self._native.name()

    async def read(self, location: str, language: str) -> dict[str, Any]:
        """Read the full forecast without the tool's cache or date selection."""
        token = _native._Cancellation()
        try:
            return json.loads(await self._native.read(location, language, token))
        finally:
            token.cancel()


class OpenMeteo(WeatherBackend):
    """Open-Meteo geocoding and forecasts, without a key."""

    def __init__(self) -> None:
        self._native = _native._WeatherBackend.open_meteo()


class OpenWeatherMap(WeatherBackend):
    """OpenWeatherMap current observations and three-hour forecasts."""

    def __init__(self, *, api_key: str) -> None:
        self._native = _native._WeatherBackend.openweathermap(api_key)


class WeatherTool:
    """Use a host-selected backend and an optional default city."""

    def __init__(self, *, backend: WeatherBackend, default_location: str | None = None) -> None:
        self._native = _native._WeatherTool(backend._native, default_location)

    @classmethod
    async def create(cls, *, backend: WeatherBackend, default_location: str | None = None) -> Self:
        """Construct without I/O, as the constructor does."""
        return cls(backend=backend, default_location=default_location)

    @staticmethod
    def definition() -> dict[str, Any]:
        """The Rust input and result schemas, without credentials or host settings."""
        return json.loads(_native._WeatherTool.definition_json())

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Look up a city, sharing the cache between local dates."""
        token = _native._Cancellation()
        try:
            return json.loads(
                await self._native.call(json.dumps(arguments, allow_nan=False), token)
            )
        finally:
            token.cancel()

    async def get_weather(
        self,
        location: str | None = None,
        *,
        day_offset: int | None = None,
        language: str | None = None,
    ) -> dict[str, Any]:
        """Current conditions and a local forecast. Tomorrow has day_offset=1."""
        return await self.call(
            {"location": location, "day_offset": day_offset, "language": language}
        )
