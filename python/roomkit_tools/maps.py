"""Travel time and distance using a host-selected routing service."""

from __future__ import annotations

import json
from typing import Any, Self

from . import _native


class RouteBackend:
    """Base for packaged route providers implemented in Rust."""

    _native: _native._RouteBackend

    def name(self) -> str:
        """Stable service identifier."""
        return self._native.name()

    async def route(self, origin: str, destination: str, mode: str) -> dict[str, Any]:
        """Resolve two places and estimate distance in metres and time in seconds."""
        token = _native._Cancellation()
        try:
            return json.loads(await self._native.route(origin, destination, mode, token))
        finally:
            token.cancel()


class Osrm(RouteBackend):
    """Photon and OSRM public services for occasional requests."""

    def __init__(self) -> None:
        self._native = _native._RouteBackend.osrm()


class GraphHopper(RouteBackend):
    """GraphHopper geocoding and routing."""

    def __init__(self, *, api_key: str) -> None:
        self._native = _native._RouteBackend.graphhopper(api_key)


class RouteTool:
    """Use a backend chosen by the host."""

    def __init__(self, *, backend: RouteBackend) -> None:
        self._native = _native._RouteTool(backend._native)

    @classmethod
    async def create(cls, *, backend: RouteBackend) -> Self:
        """Build without network access."""
        return cls(backend=backend)

    @staticmethod
    def definition() -> dict[str, Any]:
        """Return the Rust tool contract."""
        return json.loads(_native._RouteTool.definition_json())

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Resolve and route under one cancellable deadline."""
        token = _native._Cancellation()
        try:
            return json.loads(
                await self._native.call(json.dumps(arguments, allow_nan=False), token)
            )
        finally:
            token.cancel()

    async def get_route(
        self, origin: str, destination: str, *, mode: str | None = None
    ) -> dict[str, Any]:
        """Estimate a driving, walking or cycling route."""
        return await self.call({"origin": origin, "destination": destination, "mode": mode})
