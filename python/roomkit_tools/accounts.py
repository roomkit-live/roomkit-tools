"""Session-scoped native account tools. No credentials or prompts in discovery."""

from __future__ import annotations

import json
from typing import Any, Protocol

from . import _native


def _encode(value: Any) -> str:
    try:
        return json.dumps(value, allow_nan=False)
    except (TypeError, ValueError, RecursionError) as exc:
        raise _native.InvalidInputError("Invalid account data") from exc


class AppleMail:
    """Read the combined Inbox of the accounts in Mail on this Mac."""

    def __init__(self) -> None:
        self._session = _native._AppleMail()

    def is_available(self) -> bool:
        return self._session.is_available()

    def definitions(self) -> list[dict[str, Any]]:
        return json.loads(self._session.definitions())

    async def _run(self, name: str | None, arguments: dict[str, Any]) -> dict[str, Any]:
        token = _native._Cancellation()
        try:
            return json.loads(await self._session.call(name, _encode(arguments), token))
        finally:
            token.cancel()

    async def probe(self) -> None:
        """Check access without reading message bodies."""
        await self._run(None, {})

    async def call(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        """Read headers or the body of a previously listed message."""
        return await self._run(name, arguments)


class GraphBackend(Protocol):
    """Host authentication and per-change consent for one delegated account."""

    async def request(self, request: dict[str, Any]) -> dict[str, Any]:
        """Send once, relative to Graph /v1.0/me, with a fresh permission check."""
        ...

    async def approve(self, review: dict[str, Any]) -> bool:
        """Show the exact operation, arguments and verified current name to the user."""
        ...


class MicrosoftGraph:
    """Tools for one host-selected Graph service, scoped to a single backend."""

    def __init__(self, service: str, write: bool, backend: GraphBackend) -> None:
        self._service = service
        self._write = write
        self._backend = backend
        self._definitions = _native._GraphCall.definitions(service, write)

    def definitions(self) -> list[dict[str, Any]]:
        return json.loads(self._definitions)

    def changes_state(self, name: str) -> bool:
        return _native._GraphCall.changes_state(self._service, self._write, name)

    async def probe(self) -> None:
        """Read and discard one sample."""
        await self._run(None, {})

    async def call(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._run(name, arguments)

    async def _run(self, name: str | None, arguments: dict[str, Any]) -> dict[str, Any]:
        call = _native._GraphCall(self._service, self._write, name, _encode(arguments))
        answer: Any = None
        while True:
            kind, raw = call.advance(_encode(answer))
            data = json.loads(raw)
            if kind == "done":
                return data
            if kind == "review":
                answer = (await self._backend.approve(data)) is True
            elif kind == "request":
                answer = await self._backend.request(data)
            else:
                raise _native.ToolError("Unknown Graph operation")
