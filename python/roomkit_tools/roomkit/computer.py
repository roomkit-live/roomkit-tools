"""Individually selectable RoomKit tools for desktop observation."""

from __future__ import annotations

from typing import Any

from ..computer import ComputerActTool, ComputerInspectWindowTool, ComputerListWindowsTool
from ._adapter import _mapped, _structured, _ToolAdapter


class ComputerListWindows(_ToolAdapter[ComputerListWindowsTool]):
    """List the windows of a host-selected desktop."""

    _tool_type = ComputerListWindowsTool


class ComputerInspectWindow(_ToolAdapter[ComputerInspectWindowTool]):
    """Read a window and optionally deliver its pixels to a vision model."""

    _tool_type = ComputerInspectWindowTool

    async def handler(self, name: str, arguments: dict[str, Any]) -> str | list[Any]:
        from roomkit.core.exceptions import UnservedToolCallError

        if name != "computer_inspect_window":
            raise UnservedToolCallError(name)
        result = await _mapped(self._call(arguments))
        return _window_result(result, result["data"])


class ComputerAct(_ToolAdapter[ComputerActTool]):
    """Apply one input to the target desktop window."""

    _tool_type = ComputerActTool

    async def handler(self, name: str, arguments: dict[str, Any]) -> str | list[Any]:
        from roomkit.core.exceptions import UnservedToolCallError

        if name != "computer_act":
            raise UnservedToolCallError(name)
        result = await _mapped(self._call(arguments))
        return _window_result(result, result["data"].get("observation"))


def _window_result(result: dict[str, Any], state: dict[str, Any] | None) -> str | list[Any]:
    from roomkit.providers.ai import AIImagePart, AITextPart

    if state is None or state["screenshot"] is None:
        return _structured(result)
    image = state["screenshot"]
    state["screenshot"] = None
    text = _structured(result)
    mime = image["mime_type"]
    return [
        AITextPart(text=text),
        AIImagePart(url=f"data:{mime};base64,{image['base64']}", mime_type=mime),
    ]
