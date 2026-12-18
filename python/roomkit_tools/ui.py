"""A host-scoped, agent-composed A2UI surface backed by Rust."""

from __future__ import annotations

import json
from typing import Any

from . import _native


class UiSession:
    """One view per conversation, agent and user. Use a fresh, unique surface ID."""

    def __init__(self, surface_id: str) -> None:
        self._native = _native._UiSession(surface_id)

    @staticmethod
    def definition(name: str) -> dict[str, Any]:
        """Return the Rust contract for show_ui, update_ui or dismiss_ui."""
        return json.loads(_native._UiSession.definition_json(name))

    async def call(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        """Apply an operation. Deliver data.messages to the renderer in revision order."""
        token = _native._Cancellation()
        try:
            return json.loads(
                await self._native.call(name, json.dumps(arguments, allow_nan=False), token)
            )
        finally:
            token.cancel()

    async def accept_action(self, message: dict[str, Any]) -> dict[str, Any]:
        """Validate one user action per revision. Send the reply as untrusted user data."""
        return json.loads(await self._native.accept_action(json.dumps(message, allow_nan=False)))
