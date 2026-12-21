"""Window observations on a desktop selected by the host."""

from __future__ import annotations

import json
from abc import ABC, abstractmethod
from enum import StrEnum
from typing import Any, ClassVar

from . import _native


class ComputerBackend(ABC):
    """A host-selected desktop that returns bounded data and text for each observation."""

    def is_available(self) -> bool:
        """Report availability without starting a process or observing the desktop."""
        return True

    @abstractmethod
    async def list_windows(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Return visible windows and their handles."""

    @abstractmethod
    async def inspect_window(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Return accessibility text and any requested screenshot."""

    async def act(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Apply one action if this backend supports control."""
        raise _native.UnsupportedResourceError("This desktop backend only supports observation.")


async def _call(
    driver: _native._ComputerDriver, name: str, arguments: dict[str, Any]
) -> dict[str, Any]:
    token = _native._Cancellation()
    try:
        body = await driver.call(name, json.dumps(arguments, allow_nan=False), token)
        return json.loads(body)
    finally:
        token.cancel()


class CursorStatus(StrEnum):
    """Host lifecycle events understood by the macOS overlay."""

    Listening = "idle"
    Transcribing = "transcribing"
    Thinking = "thinking"
    Observing = "looking"
    Executing = "acting"
    Moving = "moving"
    Clicking = "clicking"
    Completed = "completed"
    Interrupted = "interrupted"
    Connecting = "connecting"
    Hearing = "hearing"
    Speaking = "speaking"
    Checking = "checking"
    Opening = "opening"
    Typing = "typing"
    DoubleClicking = "double_clicking"
    Scrolling = "scrolling"
    Dragging = "dragging"
    Confirm = "confirm"
    Blocked = "blocked"
    Stopped = "stopped"


class NativeCursor:
    """Show Rust driver events and captions on the macOS overlay."""

    def __init__(self) -> None:
        self._native = _native._NativeCursor()

    async def start(self) -> None:
        await self._native.start()

    def check(self) -> None:
        self._native.check()

    async def draw(self, event: dict[str, Any]) -> None:
        await self._native.draw(json.dumps(event, allow_nan=False))

    async def update(self, status: CursorStatus, text: str | None, complete: bool) -> None:
        await self._native.update(status.value, text, complete)

    async def close(self) -> None:
        await self._native.close()


class NativeScreen:
    """Keep the latest main-display frame in the Rust capture session."""

    def __init__(self) -> None:
        self._native = _native._NativeScreen()

    async def start(self) -> None:
        await self._native.start()

    def check(self) -> None:
        self._native.check()

    def sequence(self) -> int:
        return self._native.sequence()

    def frame(self) -> tuple[bytes, int, int]:
        return self._native.frame()

    async def fresh_frame(self, after: int) -> tuple[bytes, int, int]:
        return await self._native.fresh_frame(after)

    async def close(self) -> None:
        await self._native.close()


class DesktopViews:
    """Bind OCR and Dock observations to one Rust-owned image at a time."""

    def __init__(self) -> None:
        self._native = _native._DesktopViews()

    def sequence(self) -> int:
        return self._native.sequence()

    def clear(self) -> int:
        return self._native.clear()

    def prepare(self, sequence: int, jpeg: bytes, width: int, height: int) -> bytes:
        return self._native.prepare(sequence, jpeg, width, height)

    def publish(self, sequence: int, dock: list[dict], blocks: list[dict]) -> str:
        return self._native.publish(sequence, json.dumps(dock), json.dumps(blocks))

    def resolve(self, key: str, jpeg: bytes, dock: list[dict]) -> dict[str, Any]:
        return json.loads(self._native.resolve(key, jpeg, json.dumps(dock)))


class ClickSequence:
    """Bind short named continuations to fresh local frames in Rust."""

    def __init__(self, steps: list[dict[str, Any]], sequence: int) -> None:
        self._native = _native._ClickSequence(json.dumps(steps), sequence)

    def remaining(self) -> int:
        return self._native.remaining()

    def candidate(self, views: DesktopViews, receipt: dict[str, Any]) -> str | None:
        return self._native.candidate(views._native, json.dumps(receipt))

    def accept_accessible(self, views: DesktopViews, label: str, application: str) -> int:
        """Accept a unique native hit for a missing OCR label on the same display."""
        return self._native.accept_accessible(views._native, label, application)

    def accept(self, views: DesktopViews, key: str, application: str) -> int:
        return self._native.accept(views._native, key, application)


class NativeMouse:
    """Host-only control of the physical macOS pointer on the main display."""

    def __init__(self) -> None:
        self._native = _native._NativeMouse()

    async def _request(
        self,
        pixel: tuple[int, int, int, int] | None = None,
        action: tuple[str, int] | None = None,
        label: str | None = None,
        scroll: tuple[str, int, int] | None = None,
    ) -> dict[str, Any]:
        token = _native._Cancellation()
        try:
            return json.loads(await self._native.call(token, pixel, action, label, scroll))
        finally:
            token.cancel()

    async def dock_items(self) -> dict[str, Any]:
        """List the main Dock in visual order. Non-app items have no target."""
        return await self._request()

    async def label_target(self, label: str) -> dict[str, Any]:
        """Resolve one visible control by its accessible label in the front window."""
        return await self._request(label=label)

    async def target(self, x: int, y: int, width: int, height: int) -> dict[str, Any]:
        """Resolve a pixel of a complete main-display image to a checked target."""
        return await self._request(pixel=(x, y, width, height))

    async def perform(self, target_id: str, click: bool) -> dict[str, Any]:
        """Move the real pointer to a resolved target and optionally left-click once."""
        if not isinstance(click, bool):
            raise TypeError("click must be a bool")
        return await self._request(action=(target_id, int(click)))

    async def double_click(self, target_id: str) -> dict[str, Any]:
        """Move once and send a native left double-click to a resolved target."""
        return await self._request(action=(target_id, 2))

    async def scroll(self, target_id: str, delta_x: int, delta_y: int) -> dict[str, Any]:
        """Move to a checked target and scroll in lines. Positive delta_y scrolls up."""
        return await self._request(scroll=(target_id, delta_x, delta_y))

    def cursor_events(self) -> list[dict[str, Any]]:
        """Start or drain pointer telemetry in desktop points."""
        return json.loads(self._native.cursor_events())

    def stop(self) -> None:
        """Cancel gestures and disable the session permanently."""
        self._native.stop()


class NativeDriver(ComputerBackend):
    """Native local desktop. Input is off until the host binds one window."""

    def __init__(self) -> None:
        self._native = _native._ComputerDriver.native()

    def enable_control(self, window_id: str) -> None:
        """Bind input to one listed window for the lifetime of this driver."""
        self._native.enable_control(window_id)

    async def keyboard_target(self) -> dict[str, Any]:
        """Resolve the bound foreground keyboard target for immediate host use only."""
        token = _native._Cancellation()
        try:
            return json.loads(await self._native.keyboard_target(token))
        finally:
            token.cancel()

    def cursor_events(self) -> list[dict[str, Any]]:
        """Start or drain the host's bounded cursor feed. Coordinates use desktop points."""
        return json.loads(self._native.cursor_events())

    def stop(self) -> None:
        """Permanently stop native input, including queued actions. Reads remain available."""
        self._native.stop()

    async def act(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Apply one action to the bound window after inspection."""
        return await _call(self._native, "computer_act", arguments)

    def is_available(self) -> bool:
        """Whether this system has a backend. Permission checks happen on use."""
        return self._native.is_available()

    async def list_windows(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await _call(self._native, "computer_list_windows", arguments)

    async def inspect_window(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await _call(self._native, "computer_inspect_window", arguments)


class CuaDriver(ComputerBackend):
    """Command and arguments that launch Cua Driver over stdio on the chosen desktop."""

    def __init__(self, program: str, args: list[str]) -> None:
        self._native = _native._ComputerDriver(program, args)

    @classmethod
    def detect_local(cls) -> CuaDriver | None:
        """Return the installed local driver, if discoverable."""
        driver = _native._ComputerDriver.detect_local()
        if driver is None:
            return None
        backend = cls.__new__(cls)
        backend._native = driver
        return backend

    @classmethod
    def for_space(cls, space: str) -> CuaDriver:
        """Use the installed Cua Driver in a Linux desktop Space."""
        backend = cls.__new__(cls)
        backend._native = _native._ComputerDriver.for_space(space)
        return backend

    async def capture_desktop(self) -> dict[str, Any]:
        """Capture the primary display for the host and return its single-use sequence."""
        return await _call(self._native, "capture_desktop", {})

    async def act_desktop(self, sequence: int, action: dict[str, Any]) -> dict[str, Any]:
        """Send one approved physical pointer action if the desktop is unchanged."""
        return await _call(self._native, "act_desktop", {"sequence": sequence, "action": action})

    async def close_desktop(self) -> None:
        """Invalidate the last frame and release the primary display session."""
        await _call(self._native, "close_desktop", {})

    def is_available(self) -> bool:
        return self._native.is_available()

    async def list_windows(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await _call(self._native, "computer_list_windows", arguments)

    async def inspect_window(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await _call(self._native, "computer_inspect_window", arguments)

    async def act(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await _call(self._native, "computer_act", arguments)


class _DesktopTool:
    _name: ClassVar[str]

    def __init__(self, backend: ComputerBackend) -> None:
        self._backend = backend

    @classmethod
    def definition(cls) -> dict[str, Any]:
        """Return fresh schemas derived from the Rust contracts."""
        return json.loads(_native._ComputerDriver.definition_json(cls._name))


class ComputerListWindowsTool(_DesktopTool):
    """List visible windows, including their application, title and handle."""

    _name = "computer_list_windows"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.list_windows(arguments)


class ComputerInspectWindowTool(_DesktopTool):
    """Read a window's accessibility tree and optionally its screenshot."""

    _name = "computer_inspect_window"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.inspect_window(arguments)


class ComputerActTool(_DesktopTool):
    """Send one window-targeted mouse, keyboard or frame action."""

    _name = "computer_act"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._backend.act(arguments)
