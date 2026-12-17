"""Window observations on a desktop selected by the host."""

from __future__ import annotations

import json
from abc import ABC, abstractmethod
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


class NativeMouse:
    """Host-only control of the physical macOS pointer on the main display."""

    def __init__(self) -> None:
        self._native = _native._NativeMouse()

    async def _request(
        self,
        pixel: tuple[int, int, int, int] | None = None,
        action: tuple[str, int] | None = None,
        label: str | None = None,
    ) -> dict[str, Any]:
        token = _native._Cancellation()
        try:
            return json.loads(await self._native.call(token, pixel, action, label))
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
