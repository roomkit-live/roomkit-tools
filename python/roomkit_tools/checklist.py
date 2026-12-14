"""One local checklist, initialized and saved by its host."""

from __future__ import annotations

import json
from typing import Any, Self

from . import _native


class ChecklistTool:
    """One independent checklist. Pass a previous result's data to restore it."""

    def __init__(self, *, initial: dict[str, Any] | None = None) -> None:
        self._native = _native._ChecklistTool(
            None if initial is None else json.dumps(initial, allow_nan=False)
        )

    @classmethod
    async def create(cls, *, initial: dict[str, Any] | None = None) -> Self:
        """Build without opening files or making network calls."""
        return cls(initial=initial)

    @staticmethod
    def definition() -> dict[str, Any]:
        """Return the Rust tool's input and output contracts."""
        return json.loads(_native._ChecklistTool.definition_json())

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Apply one validated operation and return the resulting snapshot."""
        token = _native._Cancellation()
        try:
            return json.loads(
                await self._native.call(json.dumps(arguments, allow_nan=False), token)
            )
        finally:
            token.cancel()

    async def manage_checklist(
        self, action: str, *, title: str | None = None, labels: list[str] | None = None
    ) -> dict[str, Any]:
        """Create, read, show or edit the host's list."""
        return await self.call({"action": action, "title": title, "labels": labels})
