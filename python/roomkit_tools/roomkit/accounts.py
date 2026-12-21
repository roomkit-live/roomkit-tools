"""Select one enabled operation from a host-scoped account session."""

from typing import Any

from ..accounts import AppleMail, MicrosoftGraph
from ._adapter import _ToolAdapter


class _AccountTool[T: (AppleMail, MicrosoftGraph)](_ToolAdapter[T]):
    def __init__(self, session: T, name: str) -> None:
        super().__init__(session)
        self._name = name
        self._contract = next((d for d in session.definitions() if d["name"] == name), None)
        if not self._contract:
            raise ValueError("Account operation is not enabled")

    @property
    def definition(self) -> dict[str, Any]:
        contract = self._contract
        result = {
            "name": self._name,
            "description": contract["description"],
            "parameters": contract["input_schema"],
        }
        if isinstance(self._tool, MicrosoftGraph) and self._tool.changes_state(self._name):
            result["changes_state"] = True
        return result

    async def _call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._tool.call(self._name, arguments)


class AppleMailTool(_AccountTool[AppleMail]):
    """One of the two Apple Mail reads."""

    _tool_type = AppleMail


class MicrosoftGraphTool(_AccountTool[MicrosoftGraph]):
    """One operation on the granted Microsoft service."""

    _tool_type = MicrosoftGraph
