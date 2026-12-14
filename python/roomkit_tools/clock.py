"""Local and world time, calendar facts and conversions from one host clock."""

from __future__ import annotations

import json
from typing import Any, ClassVar, Protocol, Self

from . import _native

_contract = _native._ClockContract


class ClockBackend(Protocol):
    """An injectable source of time and the user's default zone."""

    def unix_timestamp(self) -> int:
        """Current Unix seconds."""
        ...

    def timezone(self) -> str | None:
        """Default IANA zone if known."""
        ...


class SystemClock:
    """Use the host operating system's clock and zone."""

    def __init__(self) -> None:
        """Read the clock only at call time."""

    def unix_timestamp(self) -> int:
        return _contract.unix_timestamp()

    def timezone(self) -> str | None:
        return _contract.timezone()


class _ClockTool:
    _name: ClassVar[str]

    def __init__(self, *, backend: ClockBackend) -> None:
        self._backend = backend

    @classmethod
    async def create(cls, *, backend: ClockBackend) -> Self:
        return cls(backend=backend)

    @classmethod
    def definition(cls) -> dict[str, Any]:
        definition: dict[str, Any] = json.loads(_contract.definition_json(cls._name))
        return definition

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        token = _native._Cancellation()
        try:
            raw = await _contract.call(
                self._name,
                json.dumps(arguments, allow_nan=False),
                self._backend.unix_timestamp(),
                self._backend.timezone(),
                token,
            )
            output: dict[str, Any] = json.loads(raw)
            return output
        finally:
            token.cancel()


class CurrentTimeTool(_ClockTool):
    """Read the time in up to four places at the same instant."""

    _name = "get_current_time"

    async def get_current_time(
        self, timezone: str | None = None, *, compare: list[str] | None = None
    ) -> dict[str, Any]:
        return await self.call({"timezone": timezone, "compare": compare})


class DateInfoTool(_ClockTool):
    """Get weekday, ISO week and quarter in a given zone."""

    _name = "get_date_info"

    async def get_date_info(
        self, date: str | None = None, *, timezone: str | None = None
    ) -> dict[str, Any]:
        return await self.call({"date": date, "timezone": timezone})


class ConvertTimeTool(_ClockTool):
    """Convert a specific wall time using the rules on the requested date."""

    _name = "convert_time"

    async def convert_time(
        self, time: str, from_timezone: str, to_timezone: str, *, date: str | None = None
    ) -> dict[str, Any]:
        return await self.call(
            {
                "time": time,
                "from_timezone": from_timezone,
                "to_timezone": to_timezone,
                "date": date,
            }
        )
