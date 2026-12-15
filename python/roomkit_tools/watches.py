"""Host-approved numeric watches. Only the host may commit a proposal or run a check."""

from __future__ import annotations

import asyncio
import json
import math
from copy import deepcopy
from threading import Lock
from typing import Any, Protocol, Self
from urllib.parse import urlsplit

from . import _native
from .weather import WeatherBackend

_contract = _native._WatchContract


class WatchStore(Protocol):
    """Fast local storage scoped by the host, with atomic conditional writes."""

    def entries(self) -> list[dict[str, Any]]: ...
    def replace(
        self, before: dict[str, Any] | None = None, after: dict[str, Any] | None = None
    ) -> bool:
        """Insert if before is absent, delete if after is absent, reject stale records."""
        ...


class MemoryWatchStore:
    """Independent in-process snapshot store."""

    def __init__(self) -> None:
        self._rows: dict[str, dict[str, Any]] = {}
        self._lock = Lock()

    def entries(self) -> list[dict[str, Any]]:
        with self._lock:
            return deepcopy(list(reversed(self._rows.values())))

    def replace(
        self, before: dict[str, Any] | None = None, after: dict[str, Any] | None = None
    ) -> bool:
        row = before or after
        if row is None:
            return False
        key = row["watch_id"]
        with self._lock:
            if self._rows.get(key) != before or (after and after["watch_id"] != key):
                return False
            if after is None:
                del self._rows[key]
            else:
                self._rows[key] = deepcopy(after)
            return True


class WatchBackend(Protocol):
    """A named read-only numeric service. Names must be stable across restarts."""

    def name(self) -> str: ...
    async def read(self, resource: str, measure: str, reading_unit: str) -> float | None: ...


class WatchExtractor(Protocol):
    """Verify the requested reading in untrusted text or return None."""

    async def extract(self, page: str, measure: str, reading_unit: str) -> float | None: ...


class WebWatch:
    """Fetch a bounded public HTTPS page and delegate extraction to the host."""

    def __init__(self, *, extractor: WatchExtractor) -> None:
        self._extractor = extractor

    def name(self) -> str:
        return "web"

    async def read(self, resource: str, measure: str, reading_unit: str) -> float | None:
        from . import WebFetchTool

        if not resource.startswith("https://") or any(c in resource for c in "?#\\"):
            raise _native.InvalidInputError("Expected a direct HTTPS page")
        fetch = WebFetchTool(
            allowed_origins=[f"https://{urlsplit(resource).netloc}"],
            max_redirects=0,
            max_output_bytes=24000,
        )
        data = (await fetch.call({"url": resource, "format": "text"}))["data"]
        if not data["http_ok"] or data["truncated"] or not data["content"].strip():
            return None
        return await self._extractor.extract(data["content"], measure, reading_unit)


class WeatherWatch:
    """Read current conditions from the selected provider, without a model."""

    def __init__(self, *, backend: WeatherBackend) -> None:
        self._backend = backend

    def name(self) -> str:
        return f"weather:{self._backend.name()}"

    async def read(self, resource: str, measure: str, reading_unit: str) -> float | None:
        report = await self._backend.read(resource, "en")
        units = {
            "temperature_c": "°C",
            "humidity_percent": "%",
            "wind_kph": "km/h",
            "precipitation_mm": "mm",
        }
        return report.get(measure) if units.get(measure) == reading_unit else None


class TwelveDataWatch:
    """A single SYMBOL:EXCHANGE regular-session price in the requested currency."""

    def __init__(self, *, api_key: str) -> None:
        self._native = _native._TwelveDataWatch(api_key)

    def name(self) -> str:
        return self._native.name()

    async def read(self, resource: str, measure: str, reading_unit: str) -> float | None:
        token = _native._Cancellation()
        try:
            return await self._native.read(resource, measure, reading_unit, token)
        finally:
            token.cancel()


class WatchTool:
    """Bind one observation source and a host-selected store. No implicit scheduler."""

    def __init__(self, *, backend: WatchBackend, store: WatchStore) -> None:
        self._backend = backend
        self._store = store

    @classmethod
    async def create(cls, *, backend: WatchBackend, store: WatchStore) -> Self:
        return cls(backend=backend, store=store)

    @staticmethod
    def definition() -> dict[str, Any]:
        definition: dict[str, Any] = json.loads(_contract.definition_json())
        return definition

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Only inspect or propose. Never approve, sample or notify from a model call."""
        rows = [] if arguments.get("action") == "create" else self._store.entries()
        text = _contract.plan(
            self._backend.name(),
            json.dumps(arguments, allow_nan=False),
            json.dumps(rows, allow_nan=False),
        )
        return {"data": json.loads(text), "text": text}

    async def manage_watches(
        self,
        action: str,
        *,
        watch_id: str | None = None,
        title: str | None = None,
        resource: str | None = None,
        measure: str | None = None,
        reading_unit: str | None = None,
        comparison: str | None = None,
        threshold: float | None = None,
        every_minutes: int | None = None,
        duration_days: int | None = None,
    ) -> dict[str, Any]:
        """Read or request approval for one operation."""
        return await self.call(
            {
                "action": action,
                "watch_id": watch_id,
                "title": title,
                "resource": resource,
                "measure": measure,
                "reading_unit": reading_unit,
                "comparison": comparison,
                "threshold": threshold,
                "every_minutes": every_minutes,
                "duration_days": duration_days,
            }
        )

    def commit(self, change: dict[str, Any], watch_id: str) -> None:
        """Host only. Pass the reviewed result's data, assigning a new ID for create."""
        updated = json.loads(
            _contract.commit(self._backend.name(), json.dumps(change, allow_nan=False), watch_id)
        )
        previous = change["watches"]
        if not self._store.replace(previous[0] if previous else None, updated):
            raise _native.InvalidInputError("Watch changed. Refresh before retrying")

    async def check(self, watch: dict[str, Any]) -> dict[str, Any] | None:
        """Host only. Return None for a stale check. Alert only on a committed match."""
        watch = deepcopy(watch)
        if watch not in self._store.entries():
            return None
        snapshot = json.dumps(watch, allow_nan=False)
        name = self._backend.name()
        value = None
        failed = False
        if _contract.due(name, snapshot):
            rule = watch["proposal"]
            try:
                async with asyncio.timeout(90):
                    value = await self._backend.read(
                        rule["resource"], rule["measure"], rule["reading_unit"]
                    )
                if value is None or type(value) not in (int, float) or not math.isfinite(value):
                    value = None
            except (PermissionError, _native.AccessRefusedError):
                raise
            except Exception:
                value = None
                failed = True
        updated = json.loads(_contract.record(name, snapshot, value, failed))
        return updated if self._store.replace(watch, updated) else None
