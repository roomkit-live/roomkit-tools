"""Read-only agenda and reminder tools with independent host-selected providers."""

from __future__ import annotations

import asyncio
import json
from typing import Any, Protocol, Self

from . import _native

_contract = _native._AgendaContract


class CalendarBackend(Protocol):
    """Provide events in local time, using date-only values for all-day events."""

    def name(self) -> str:
        """Stable service identifier."""
        ...

    async def events(self, date: str) -> list[dict[str, Any]]:
        """Return title, start, exclusive end and optional location for one local day."""
        ...


class ReminderBackend(Protocol):
    """Provide incomplete reminders, including undated ones if no day was requested."""

    def name(self) -> str:
        """Stable service identifier."""
        ...

    async def reminders(self, date: str | None) -> list[dict[str, Any]]:
        """Return title and optional local due date or date and time."""
        ...


class AppleCalendar:
    """Read the calendars configured in macOS via EventKit."""

    def __init__(self) -> None:
        """Construct a provider without opening the event store."""
        self._name, self._available = _contract.apple_provider(False)

    def is_available(self) -> bool:
        """Check platform support without requesting access."""
        return self._available

    def name(self) -> str:
        return self._name

    async def events(self, date: str) -> list[dict[str, Any]]:
        token = _native._Cancellation()
        try:
            rows: list[dict[str, Any]] = json.loads(await _contract.apple_events(date, token))
            return rows
        finally:
            token.cancel()


class AppleReminders:
    """Read the incomplete reminders configured in macOS via EventKit."""

    def __init__(self) -> None:
        """Construct a provider without opening the event store."""
        self._name, self._available = _contract.apple_provider(True)

    def is_available(self) -> bool:
        """Check platform support without requesting access."""
        return self._available

    def name(self) -> str:
        return self._name

    async def reminders(self, date: str | None) -> list[dict[str, Any]]:
        token = _native._Cancellation()
        try:
            rows: list[dict[str, Any]] = json.loads(await _contract.apple_reminders(date, token))
            return rows
        finally:
            token.cancel()


def _render(
    provider: str, date: str | None, rows: list[dict[str, Any]], reminders: bool
) -> dict[str, Any]:
    try:
        payload = json.dumps(rows, allow_nan=False)
    except (TypeError, ValueError) as error:
        raise _native.UnsupportedResourceError("Malformed calendar or reminder result") from error
    output: dict[str, Any] = json.loads(_contract.render(provider, date, payload, reminders))
    return output


class AgendaTool:
    """Daily agenda from a calendar backend selected by the host."""

    def __init__(self, *, backend: CalendarBackend) -> None:
        self._backend = backend

    @classmethod
    async def create(cls, *, backend: CalendarBackend) -> Self:
        return cls(backend=backend)

    @staticmethod
    def definition() -> dict[str, Any]:
        definition: dict[str, Any] = json.loads(_contract.definition_json(False))
        return definition

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        date = _contract.resolve(json.dumps(arguments, allow_nan=False), False)
        assert date is not None
        try:
            async with asyncio.timeout(30):
                rows = await self._backend.events(date)
        except TimeoutError as error:
            raise _native.LimitExceededError("Calendar lookup timed out") from error
        return _render(self._backend.name(), date, rows, False)

    async def get_agenda(self, date: str | None = None) -> dict[str, Any]:
        """Read events overlapping the selected day, defaulting to today."""
        return await self.call({"date": date})


class RemindersTool:
    """Open reminders from a reminder backend selected by the host."""

    def __init__(self, *, backend: ReminderBackend) -> None:
        self._backend = backend

    @classmethod
    async def create(cls, *, backend: ReminderBackend) -> Self:
        return cls(backend=backend)

    @staticmethod
    def definition() -> dict[str, Any]:
        definition: dict[str, Any] = json.loads(_contract.definition_json(True))
        return definition

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        date = _contract.resolve(json.dumps(arguments, allow_nan=False), True)
        try:
            async with asyncio.timeout(30):
                rows = await self._backend.reminders(date)
        except TimeoutError as error:
            raise _native.LimitExceededError("Reminder lookup timed out") from error
        return _render(self._backend.name(), date, rows, True)

    async def get_reminders(self, date: str | None = None) -> dict[str, Any]:
        """Read all incomplete reminders or filter by due date."""
        return await self.call({"date": date})
