"""Explicit, bounded lighting and switch control through a host-selected provider."""

from __future__ import annotations

import asyncio
import json
from dataclasses import asdict, dataclass
from typing import Any, Protocol, Self

from . import _native
from .home import HomeSnapshot, HubitatReader

_contract = _native._HomeControlContract


@dataclass(frozen=True)
class HomeChange:
    """An observation after the change, including whether the request was confirmed."""

    snapshot: HomeSnapshot
    confirmed: bool


class HomeControlBackend(Protocol):
    def name(self) -> str:
        """Stable source name."""
        ...

    async def apply(
        self,
        action: str,
        device: str | None = None,
        room: str | None = None,
        category: str | None = None,
        level: int | None = None,
        all_lights: bool | None = None,
        hue: int | None = None,
        saturation: int | None = None,
        kelvin: int | None = None,
    ) -> HomeChange:
        """Issue at most one command and return a fresh observation."""
        ...


class HubitatCommander(HubitatReader, Protocol):
    async def send(self, method: str, arguments: dict[str, Any]) -> None:
        """Send a lighting or switch command once. Raise on rejection."""
        ...


class HubitatControlBackend:
    """Resolve a target, issue one typed command and check the same device IDs."""

    def __init__(self, client: HubitatCommander) -> None:
        self._client = client

    def name(self) -> str:
        return "hubitat"

    async def apply(
        self,
        action: str,
        device: str | None = None,
        room: str | None = None,
        category: str | None = None,
        level: int | None = None,
        all_lights: bool | None = None,
        hue: int | None = None,
        saturation: int | None = None,
        kelvin: int | None = None,
    ) -> HomeChange:
        encoded = json.dumps(
            dict(
                action=action,
                device=device,
                room=room,
                category=category,
                level=level,
                all_lights=all_lights,
                hue=hue,
                saturation=saturation,
                kelvin=kelvin,
            ),
            allow_nan=False,
        )
        request = _contract.request(encoded)
        before = await self._client.live_context(json.loads(request))
        plan = _contract.plan(encoded, before)
        call = json.loads(plan)
        await self._client.send(call["method"], call["arguments"])
        # A device may report the previous state briefly after acknowledging a command.
        # Only read again, on the original connection and against the original targets.
        for delay in (0, *call["recheck_ms"]):
            if delay:
                await asyncio.sleep(delay / 1000)
            after = await self._client.live_context(json.loads(request))
            data = json.loads(_contract.observe(encoded, plan, after))
            if data["confirmed"]:
                break
        return HomeChange(HomeSnapshot(**data["snapshot"]), data["confirmed"])


class HomeControlTool:
    """Independently authorized controls. No implicit writes from status requests."""

    def __init__(self, *, backend: HomeControlBackend) -> None:
        self._backend = backend

    @classmethod
    async def create(cls, *, backend: HomeControlBackend) -> Self:
        return cls(backend=backend)

    @staticmethod
    def definition() -> dict[str, Any]:
        result: dict[str, Any] = json.loads(_contract.definition_json())
        return result

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        command = json.loads(_contract.resolve(json.dumps(arguments, allow_nan=False)))
        # Preserve existing providers' signatures for commands that use no color fields.
        for key in ("hue", "saturation", "kelvin"):
            if command[key] is None:
                del command[key]
        try:
            async with asyncio.timeout(25):
                observed = await self._backend.apply(**command)
        except TimeoutError as exc:
            raise _native.LimitExceededError("Home change unconfirmed. Do not retry.") from exc
        result: dict[str, Any] = json.loads(
            _contract.render(self._backend.name(), json.dumps(asdict(observed), allow_nan=False))
        )
        return result

    async def control_home_device(
        self,
        action: str,
        device: str | None = None,
        room: str | None = None,
        category: str | None = None,
        level: int | None = None,
        all_lights: bool | None = None,
        hue: int | None = None,
        saturation: int | None = None,
        kelvin: int | None = None,
    ) -> dict[str, Any]:
        """Change a named light or switch, or all lights in a named room."""
        return await self.call(
            dict(
                action=action,
                device=device,
                room=room,
                category=category,
                level=level,
                all_lights=all_lights,
                hue=hue,
                saturation=saturation,
                kelvin=kelvin,
            )
        )
