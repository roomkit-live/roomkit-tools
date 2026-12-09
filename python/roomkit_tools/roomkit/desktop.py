"""Individually selectable RoomKit tools for simple desktop assistance."""

from __future__ import annotations

from typing import Any

from ..desktop import (
    AppListTool,
    AppOpenTool,
    ClipboardPasteTool,
    ClipboardReadTool,
    ClipboardWriteTool,
    ScreenCaptureTool,
)
from ._adapter import _mapped, _structured, _ToolAdapter


class ScreenCapture(_ToolAdapter[ScreenCaptureTool]):
    """Look at the person's screen; the pixels go to a vision model as an image part."""

    _tool_type = ScreenCaptureTool

    async def handler(self, name: str, arguments: dict[str, Any]) -> str | list[Any]:
        from roomkit.core.exceptions import UnservedToolCallError
        from roomkit.providers.ai import AIImagePart, AITextPart

        if name != "screen_capture":
            raise UnservedToolCallError(name)
        result = await _mapped(self._call(arguments))
        image = result["data"]["image"]
        result["data"]["image"] = None
        text = _structured(result)
        mime = image["mime_type"]
        return [
            AITextPart(text=text),
            AIImagePart(url=f"data:{mime};base64,{image['base64']}", mime_type=mime),
        ]


class ClipboardRead(_ToolAdapter[ClipboardReadTool]):
    """Read the text the person copied."""

    _tool_type = ClipboardReadTool


class ClipboardWrite(_ToolAdapter[ClipboardWriteTool]):
    """Put text on the clipboard for the person to paste."""

    _tool_type = ClipboardWriteTool


class ClipboardPaste(_ToolAdapter[ClipboardPasteTool]):
    """Paste text where the person put the keyboard focus."""

    _tool_type = ClipboardPasteTool


class AppList(_ToolAdapter[AppListTool]):
    """List the installed applications."""

    _tool_type = AppListTool


class AppOpen(_ToolAdapter[AppOpenTool]):
    """Open an application, a web page or a mail address."""

    _tool_type = AppOpenTool
