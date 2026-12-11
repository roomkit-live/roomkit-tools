"""Simple desktop assistance: look at the screen, take a photo with a camera,
use the clipboard and the selection, name the window in front, set the volume,
press media keys, start a timer and open applications.

The person drives; each tool does one action when asked. These tools do not
filter what they see or copy: the person keeps secrets off the screen and out of
the clipboard before asking. What works depends on the system and the desktop:
each tool's ``is_available()`` says whether the host's desktop serves it.
"""

from __future__ import annotations

import json
import unicodedata
from typing import Any, ClassVar
from urllib.parse import urlsplit

from . import _native
from ._events import _EventStream

# The messages are Rust's, whose errors read "<category>: <message>".
_UNSUPPORTED = "Unsupported resource: This desktop does not support this action."

_TOOLS = (
    "screen_capture",
    "camera_list",
    "camera_capture",
    "clipboard_read",
    "clipboard_write",
    "clipboard_paste",
    "active_window",
    "selected_text",
    "audio_volume",
    "media_control",
    "timer_start",
    "timer_list",
    "timer_cancel",
    "app_list",
    "app_open",
)


class DesktopBackend:
    """A host-selected desktop that returns bounded data and text for each action.

    Each action a desktop does not implement reports an unsupported resource.
    """

    def is_available(self) -> bool:
        """Report availability without starting a process or reading the screen or clipboard."""
        return True

    def supports(self, tool: str) -> bool:
        """Whether this desktop serves the tool whose definition is named ``tool``.

        Found under the same rules as :meth:`is_available`; by default, every
        desktop tool of an available desktop.
        """
        return tool in _TOOLS and self.is_available()

    async def capture_screen(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Capture the frontmost window or the whole main display."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def list_cameras(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """List the cameras, the default one first."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def capture_camera(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Take a photo with the named camera or the default one."""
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

    async def active_window(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Name the application, title and page of the window in front."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def selected_text(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Read the text selected in the window in front."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def audio_volume(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Change the output volume and mute as asked, then read them."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def control_media(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Press a media key for the player in use."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def start_timer(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Start a timer that tells the person when it ends."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def list_timers(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """List the timers this desktop runs."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def cancel_timer(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Cancel a timer this desktop runs."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def list_applications(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """List the installed applications."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def open_application(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Open an installed application, a URL, or a URL in an application."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)


class LocalDesktop(DesktopBackend):
    """The host's own desktop: macOS, Windows, or a Linux X11 or Wayland session.

    What it serves depends on the system and the desktop: everything on macOS,
    Windows and X11; all but ``active_window`` under Wayland, where
    ``clipboard_paste`` and ``screen_capture`` go through the desktop portals
    on GNOME and KDE Plasma, which ask the person; without a graphical session,
    only the cameras, ``audio_volume`` and ``media_control``. A tool it does
    not serve reports an unsupported resource naming the platform.

    Every call runs the system's helper programs with the host's environment;
    a missing one is reported by name with the package that provides it.
    Windows is driven through Win32. The cameras go through AVFoundation on
    macOS and WinRT on Windows; Linux takes the photo with ``ffmpeg``. The
    first photo asks the person to allow the camera where the system does.
    Omitted limits use the Rust defaults.

    ``timer_shortcut`` names the person's shortcut that starts a Clock timer on
    macOS, given the length in seconds as text (the desktop guide says how to
    create it). Without it, and on Linux, this application runs the timer and
    shows a notification when it ends, while the desktop is alive.
    """

    def __init__(
        self,
        *,
        max_text_bytes: int | None = None,
        max_edge: int | None = None,
        max_image_bytes: int | None = None,
        timeout_ms: int | None = None,
        timer_shortcut: str | None = None,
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
        self._native = _native._LocalDesktop(json.dumps(options, allow_nan=False), timer_shortcut)

    def is_available(self) -> bool:
        return self._native.is_available()

    def supports(self, tool: str) -> bool:
        return self._native.supports(tool)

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

    async def list_cameras(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("camera_list", arguments)

    async def capture_camera(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("camera_capture", arguments)

    async def read_clipboard(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("clipboard_read", arguments)

    async def write_clipboard(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("clipboard_write", arguments)

    async def paste(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("clipboard_paste", arguments)

    async def active_window(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("active_window", arguments)

    async def selected_text(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("selected_text", arguments)

    async def audio_volume(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("audio_volume", arguments)

    async def control_media(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("media_control", arguments)

    async def start_timer(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("timer_start", arguments)

    async def list_timers(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("timer_list", arguments)

    async def cancel_timer(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("timer_cancel", arguments)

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

    def is_available(self) -> bool:
        """Whether the host's desktop serves this tool.

        Found without starting a process or reading the screen or the clipboard.
        """
        return self._backend.supports(self._name)


class ScreenCaptureTool(_DesktopTool):
    """Look at what the person sees: the frontmost window or the main display."""

    _name = "screen_capture"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.capture_screen(arguments)


class CameraListTool(_DesktopTool):
    """List the cameras a photo can be taken with."""

    _name = "camera_list"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.list_cameras(arguments)


class CameraCaptureTool(_DesktopTool):
    """Take a photo with a camera and look at it."""

    _name = "camera_capture"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        camera = arguments.get("camera")
        if isinstance(camera, str) and not camera.strip():
            raise _native.InvalidInputError(
                "Invalid input: Name a camera from camera_list, or omit camera for the default one."
            )
        return await self._backend.capture_camera(arguments)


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


class ActiveWindowTool(_DesktopTool):
    """Name the window the person is looking at, without capturing it."""

    _name = "active_window"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.active_window(arguments)


class SelectedTextTool(_DesktopTool):
    """Read the text the person selected."""

    _name = "selected_text"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.selected_text(arguments)


class AudioVolumeTool(_DesktopTool):
    """Read or change the output volume."""

    _name = "audio_volume"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        level = arguments.get("level")
        if level is not None and (
            isinstance(level, bool) or not isinstance(level, int) or not 0 <= level <= 100
        ):
            raise _native.InvalidInputError("Invalid input: The volume level goes from 0 to 100.")
        return await self._backend.audio_volume(arguments)


class MediaControlTool(_DesktopTool):
    """Press a media key: play or pause, next or previous track."""

    _name = "media_control"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.control_media(arguments)


class TimerStartTool(_DesktopTool):
    """Start a timer that tells the person when it ends."""

    _name = "timer_start"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        seconds = arguments.get("seconds")
        if (
            isinstance(seconds, int)
            and not isinstance(seconds, bool)
            and not 1 <= seconds <= 86_400
        ):
            raise _native.InvalidInputError(
                "Invalid input: A timer lasts from 1 second to 24 hours (86,400 seconds)."
            )
        label = arguments.get("label")
        if isinstance(label, str) and (
            len(label) > 100 or any(unicodedata.category(c) == "Cc" for c in label)
        ):
            raise _native.InvalidInputError(
                "Invalid input: A timer's label is one line of at most 100 characters."
            )
        return await self._backend.start_timer(arguments)


class TimerListTool(_DesktopTool):
    """List the timers this application runs."""

    _name = "timer_list"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.list_timers(arguments)


class TimerCancelTool(_DesktopTool):
    """Cancel a timer this application runs."""

    _name = "timer_cancel"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.cancel_timer(arguments)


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


class DesktopContextSource(_EventStream):
    """Iterate foreground changes for an allowlist of macOS application bundle IDs."""

    def __init__(
        self,
        applications: list[str],
        *,
        domains: list[str] | None = None,
        keyboard_activity: bool | None = None,
    ) -> None:
        self._native = _native._EventStream.desktop(applications, domains, keyboard_activity)

    @classmethod
    def with_browser_keyboard_activity(
        cls,
        applications: list[str],
        *,
        domains: list[str],
        keyboard_activity: bool | None = None,
    ) -> DesktopContextSource:
        """Also report recent keyboard activity while an approved browser domain is visible."""
        source = cls.__new__(cls)
        source._native = _native._EventStream.desktop_with_browser_keyboard_activity(
            applications, domains, keyboard_activity
        )
        return source
