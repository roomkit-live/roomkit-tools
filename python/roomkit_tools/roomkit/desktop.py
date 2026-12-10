"""Individually selectable RoomKit tools for simple desktop assistance."""

from __future__ import annotations

from typing import Any

from ..desktop import (
    ActiveWindowTool,
    AppListTool,
    AppOpenTool,
    AudioVolumeTool,
    CameraCaptureTool,
    CameraListTool,
    ClipboardPasteTool,
    ClipboardReadTool,
    ClipboardWriteTool,
    MediaControlTool,
    ScreenCaptureTool,
    SelectedTextTool,
    TimerCancelTool,
    TimerListTool,
    TimerStartTool,
)
from ._adapter import _mapped, _structured, _ToolAdapter


def _with_image(result: dict[str, Any]) -> list[Any]:
    """The text a model reads and the image part it sees, from a result whose
    data carries the image, which the structured content leaves out."""
    from roomkit.providers.ai import AIImagePart, AITextPart

    image = result["data"]["image"]
    result["data"]["image"] = None
    text = _structured(result)
    mime = image["mime_type"]
    return [
        AITextPart(text=text),
        AIImagePart(url=f"data:{mime};base64,{image['base64']}", mime_type=mime),
    ]


class ScreenCapture(_ToolAdapter[ScreenCaptureTool]):
    """Look at the person's screen; the pixels go to a vision model as an image part."""

    _tool_type = ScreenCaptureTool

    async def handler(self, name: str, arguments: dict[str, Any]) -> str | list[Any]:
        from roomkit.core.exceptions import UnservedToolCallError

        if name != "screen_capture":
            raise UnservedToolCallError(name)
        return _with_image(await _mapped(self._call(arguments)))


class CameraList(_ToolAdapter[CameraListTool]):
    """List the cameras a photo can be taken with."""

    _tool_type = CameraListTool


class CameraCapture(_ToolAdapter[CameraCaptureTool]):
    """Take a photo with a camera; it goes to a vision model as an image part."""

    _tool_type = CameraCaptureTool

    async def handler(self, name: str, arguments: dict[str, Any]) -> str | list[Any]:
        from roomkit.core.exceptions import UnservedToolCallError

        if name != "camera_capture":
            raise UnservedToolCallError(name)
        return _with_image(await _mapped(self._call(arguments)))


class ClipboardRead(_ToolAdapter[ClipboardReadTool]):
    """Read the text the person copied."""

    _tool_type = ClipboardReadTool


class ClipboardWrite(_ToolAdapter[ClipboardWriteTool]):
    """Put text on the clipboard for the person to paste."""

    _tool_type = ClipboardWriteTool


class ClipboardPaste(_ToolAdapter[ClipboardPasteTool]):
    """Paste text where the person put the keyboard focus."""

    _tool_type = ClipboardPasteTool


class ActiveWindow(_ToolAdapter[ActiveWindowTool]):
    """Name the window the person is looking at, without capturing it."""

    _tool_type = ActiveWindowTool


class SelectedText(_ToolAdapter[SelectedTextTool]):
    """Read the text the person selected."""

    _tool_type = SelectedTextTool


class AudioVolume(_ToolAdapter[AudioVolumeTool]):
    """Read or change the output volume."""

    _tool_type = AudioVolumeTool


class MediaControl(_ToolAdapter[MediaControlTool]):
    """Press a media key: play or pause, next or previous track."""

    _tool_type = MediaControlTool


class TimerStart(_ToolAdapter[TimerStartTool]):
    """Start a timer that tells the person when it ends."""

    _tool_type = TimerStartTool


class TimerList(_ToolAdapter[TimerListTool]):
    """List the timers this application runs."""

    _tool_type = TimerListTool


class TimerCancel(_ToolAdapter[TimerCancelTool]):
    """Cancel a timer this application runs."""

    _tool_type = TimerCancelTool


class AppList(_ToolAdapter[AppListTool]):
    """List the installed applications."""

    _tool_type = AppListTool


class AppOpen(_ToolAdapter[AppOpenTool]):
    """Open an application, a web page or a mail address."""

    _tool_type = AppOpenTool
