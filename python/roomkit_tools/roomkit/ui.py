"""Individually selectable UI capabilities. Only the host can submit an action."""

from __future__ import annotations

from typing import Any, ClassVar

from ..ui import UiSession
from ._adapter import _ToolAdapter


class _UiAdapter(_ToolAdapter[UiSession]):
    _name: ClassVar[str]
    _tool_type = UiSession

    def __init__(self, session: UiSession) -> None:
        super().__init__(session)

    @property
    def definition(self) -> dict[str, Any]:
        contract = UiSession.definition(self._name)
        return {
            "name": contract["name"],
            "description": contract["description"],
            "parameters": contract["input_schema"],
            "changes_state": True,
        }

    async def _call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._tool.call(self._name, arguments)


class ShowUi(_UiAdapter):
    """Compose a view in this conversation's session."""

    _name = "show_ui"


class UpdateUi(_UiAdapter):
    """Patch the open view or replace its layout with replace=True."""

    _name = "update_ui"


class DismissUi(_UiAdapter):
    """Close this conversation's view."""

    _name = "dismiss_ui"
