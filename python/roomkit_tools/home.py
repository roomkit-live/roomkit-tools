"""Read current smart home states through a host-selected connection."""

from __future__ import annotations

import asyncio
import json
from dataclasses import asdict, dataclass
from typing import Any, Protocol, Self

from . import _native

_contract = _native._HomeContract


@dataclass(frozen=True)
class HomeSnapshot:
    """One page of matching states supplied by a backend."""

    devices: list[dict[str, Any]]
    truncated: bool


class HubitatReader(Protocol):
    """The host controls authentication and the MCP session."""

    async def live_context(self, arguments: dict[str, Any]) -> str:
        """Read JSON text from hubitat_get_live_context."""
        ...


class HomeBackend(Protocol):
    """Provide fresh device states without changing any devices."""

    def name(self) -> str:
        """Stable source identifier."""
        ...

    async def read(
        self,
        room: str | None = None,
        device: str | None = None,
        category: str | None = None,
        only_on: bool | None = None,
    ) -> HomeSnapshot:
        """Return devices (label, state, optional room and detail) and truncated."""
        ...


class HubitatMcpBackend:
    """A host callback bound to hubitat_get_live_context returning its JSON text."""

    def __init__(self, reader: HubitatReader) -> None:
        self._reader = reader

    def name(self) -> str:
        return "hubitat"

    async def read(
        self,
        room: str | None = None,
        device: str | None = None,
        category: str | None = None,
        only_on: bool | None = None,
    ) -> HomeSnapshot:
        query = {"room": room, "device": device, "category": category, "only_on": only_on}
        encoded = json.dumps(query, allow_nan=False)
        raw = await self._reader.live_context(json.loads(_contract.hubitat_request(encoded)))
        if not isinstance(raw, str):
            raise _native.UnsupportedResourceError("Invalid home state response")
        return HomeSnapshot(**json.loads(_contract.parse_hubitat(encoded, raw)))


class HomeStatusTool:
    """Read one bounded snapshot from the selected backend."""

    def __init__(self, *, backend: HomeBackend) -> None:
        self._backend = backend

    @classmethod
    async def create(cls, *, backend: HomeBackend) -> Self:
        return cls(backend=backend)

    @staticmethod
    def definition() -> dict[str, Any]:
        definition: dict[str, Any] = json.loads(_contract.definition_json())
        return definition

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        query = json.loads(_contract.resolve(json.dumps(arguments, allow_nan=False)))
        try:
            async with asyncio.timeout(15):
                snapshot = await self._backend.read(**query)
        except TimeoutError as exc:
            raise _native.LimitExceededError("Home lookup timed out") from exc
        try:
            encoded = json.dumps(asdict(snapshot), allow_nan=False)
        except (ValueError, TypeError) as exc:
            raise _native.UnsupportedResourceError("Invalid home state response") from exc
        result: dict[str, Any] = json.loads(_contract.render(self._backend.name(), encoded))
        return result

    async def get_home_status(
        self,
        room: str | None = None,
        device: str | None = None,
        category: str | None = None,
        only_on: bool | None = None,
    ) -> dict[str, Any]:
        """Read device states matching the supplied filters."""
        return await self.call(
            {"room": room, "device": device, "category": category, "only_on": only_on}
        )
