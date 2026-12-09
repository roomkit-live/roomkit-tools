"""Simple desktop assistance: look at the screen, use the clipboard, open applications.

The person drives; each tool does one action when asked. These tools do not
filter what they see or copy: the person keeps secrets off the screen and out of
the clipboard before asking.
"""

from __future__ import annotations

import json
from typing import Any, ClassVar
from urllib.parse import urlsplit

from . import _native

# The messages are Rust's, whose errors read "<category>: <message>".
_UNSUPPORTED = "Unsupported resource: This desktop does not support this action."


class DesktopBackend:
    """A host-selected desktop that returns bounded data and text for each action.

    Each action a desktop does not implement reports an unsupported resource.
    """

    def is_available(self) -> bool:
        """Report availability without starting a process or reading the screen or clipboard."""
        return True

    async def capture_screen(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Capture the frontmost window or the whole main display."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def read_clipboard(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Read the clipboard's text."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def write_clipboard(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Replace the clipboard's content with text."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def paste(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Put text on the clipboard and press the paste shortcut in the focused window."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def list_applications(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """List the installed applications."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def open_application(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Open an installed application, a URL, or a URL in an application."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)


class LocalDesktop(DesktopBackend):
    """The host's own desktop, macOS or a Linux X11 or Wayland session.

    Every call runs the system's helper programs with the host's environment;
    a missing one is reported by name with the package that provides it.
    Omitted limits use the Rust defaults.
    """

    def __init__(
        self,
        *,
        max_text_bytes: int | None = None,
        max_edge: int | None = None,
        max_image_bytes: int | None = None,
        timeout_ms: int | None = None,
    ) -> None:
        options = {
            key: value
            for key, value in {
                "max_text_bytes": max_text_bytes,
                "max_edge": max_edge,
                "max_image_bytes": max_image_bytes,
                "timeout_ms": timeout_ms,
            }.items()
            if value is not None
        }
        self._native = _native._LocalDesktop(json.dumps(options, allow_nan=False))

    def is_available(self) -> bool:
        return self._native.is_available()

    async def _call(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        """Act on the desktop with the same cancellation and limits as Rust."""
        token = _native._Cancellation()
        try:
            body = await self._native.call(name, json.dumps(arguments, allow_nan=False), token)
            return json.loads(body)
        finally:
            token.cancel()

    async def capture_screen(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("screen_capture", arguments)

    async def read_clipboard(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("clipboard_read", arguments)

    async def write_clipboard(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("clipboard_write", arguments)

    async def paste(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("clipboard_paste", arguments)

    async def list_applications(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("app_list", arguments)

    async def open_application(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("app_open", arguments)


class _DesktopTool:
    _name: ClassVar[str]

    def __init__(self, backend: DesktopBackend) -> None:
        self._backend = backend

    @classmethod
    def definition(cls) -> dict[str, Any]:
        """Return fresh schemas derived from the Rust contracts."""
        return json.loads(_native._LocalDesktop.definition_json(cls._name))


class ScreenCaptureTool(_DesktopTool):
    """Look at what the person sees: the frontmost window or the main display."""

    _name = "screen_capture"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.capture_screen(arguments)


class ClipboardReadTool(_DesktopTool):
    """Read the text the person copied."""

    _name = "clipboard_read"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.read_clipboard(arguments)


class ClipboardWriteTool(_DesktopTool):
    """Put text on the clipboard for the person to paste."""

    _name = "clipboard_write"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        if not arguments.get("text"):
            raise _native.InvalidInputError("Invalid input: The text to copy is empty.")
        return await self._backend.write_clipboard(arguments)


class ClipboardPasteTool(_DesktopTool):
    """Paste text where the person put the keyboard focus."""

    _name = "clipboard_paste"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        if not arguments.get("text"):
            raise _native.InvalidInputError("Invalid input: The text to paste is empty.")
        return await self._backend.paste(arguments)


class AppListTool(_DesktopTool):
    """List the installed applications."""

    _name = "app_list"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.list_applications(arguments)


class AppOpenTool(_DesktopTool):
    """Open an application, a web page or a mail address."""

    _name = "app_open"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        url = arguments.get("url")
        if arguments.get("application") is None and url is None:
            raise _native.InvalidInputError("Invalid input: Name an application, a URL, or both.")
        if url is not None:
            _check_url(url)
        return await self._backend.open_application(arguments)


def _check_url(url: Any) -> None:
    """Accept http and https URLs with a host, and mailto URLs, as Rust does."""
    if not isinstance(url, str):
        raise _native.InvalidInputError("Invalid input: The URL must be a string.")
    parts = urlsplit(url)
    scheme = parts.scheme.lower()
    web = scheme in ("http", "https") and bool(parts.hostname)
    if url.strip() != url or not (web or scheme == "mailto"):
        raise _native.InvalidInputError(
            "Invalid input: Only http, https and mailto URLs can be opened."
        )
