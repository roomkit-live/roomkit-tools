"""Host-only macOS desktop access. Never registers tools with a model.

Obtain the user's permission before capture or control. Use a single writer,
recheck the approved target on each callback and inspect after any error.
An input may already have been delivered in part. Never retry it automatically.
"""

from __future__ import annotations

import sys
from collections.abc import Callable, Sequence
from dataclasses import dataclass, field
from types import ModuleType

from . import _native

_Point = tuple[int, int]


def _host() -> ModuleType:
    if sys.platform != "darwin":
        raise _native.UnsupportedResourceError("Foreground desktop access requires macOS.")
    return _native


@dataclass(frozen=True, slots=True)
class DesktopWindow:
    """Clipped main-display bounds in points, excluding the right and bottom edges."""

    owner: int
    id: int
    left: int
    top: int
    right: int
    bottom: int


@dataclass(frozen=True, slots=True)
class Snapshot:
    """RGB bytes, width and height, and windows from the same capture."""

    keyboard_owner: int | None
    pixels: tuple[bytes, int, int] = field(repr=False)
    windows: list[DesktopWindow] = field(repr=False)
    background: list[DesktopWindow] = field(repr=False)
    panels: list[DesktopWindow] = field(repr=False)


def capture(pid: int) -> Snapshot:
    """Capture the main display from a worker thread on macOS 14+.

    The PID partitions window metadata. Pixels may include other applications.
    """
    owner, pixels, windows, background, panels = _host()._capture(pid)
    return Snapshot(
        owner,
        pixels,
        [DesktopWindow(*w) for w in windows],
        [DesktopWindow(*w) for w in background],
        [DesktopWindow(*w) for w in panels],
    )


def focused_pid() -> int | None:
    """Return the owner of keyboard focus when Accessibility can identify it."""
    return _host()._focused_pid()


def focused_labels() -> list[str] | None:
    """Read labels of the focused button, link or menu item.

    Empty if another control or nothing has the keyboard, or if it has no label.
    ``None`` if the application did not answer: the control is then unknown, not
    harmless.
    """
    return _host()._focused_labels()


def focused_secure() -> bool:
    """Tell whether the focused control hides what is typed, as a password field does."""
    return _host()._focused_secure()


def focused_text() -> bool | None:
    """Tell whether the focused control takes a text. None if the application did not answer."""
    return _host()._focused_text()


def application_exited(pid: int) -> bool:
    """Check whether the previously observed process has terminated."""
    return _host()._application_exited(pid)


def has_modal_dialog(pid: int) -> bool:
    """Check whether the application has a modal window or sheet."""
    return _host()._has_modal_dialog(pid)


def button_labels(point: _Point) -> list[str] | None:
    """Read accessible button labels at a point on the main display.

    Empty if there is no button or if it has no label. ``None`` if the
    application did not answer: the control is then unknown, not harmless.
    """
    return _host()._button_labels(point)


def control_labels(point: _Point) -> list[str] | None:
    """Read accessible labels of any control at a point, never its value.

    Empty and ``None`` mean the same as for :func:`button_labels`.
    """
    return _host()._control_labels(point)


def close_owner(point: _Point) -> int | None:
    """Identify the owner of a close button."""
    return _host()._close_owner(point)


def menu_bar_item(point: _Point) -> int | None:
    """Return the menu bar item's opaque identity."""
    return _host()._menu_bar_item(point)


def panel_hit(point: _Point) -> tuple[int, int | None] | None:
    """Return the panel owner and the optional identity of its control."""
    return _host()._panel_hit(point)


def quit_menu_item(pid: int, point: _Point) -> bool:
    """Check whether the menu item would quit this application."""
    return _host()._quit_menu_item(pid, point)


def sheet_button(
    point: _Point, windows: Sequence[DesktopWindow]
) -> tuple[DesktopWindow, int] | None:
    """Match an enabled sheet button to a single observed window."""
    bounds = [(w.owner, w.id, w.left, w.top, w.right, w.bottom) for w in windows]
    hit = _host()._sheet_button(point, bounds)
    return (DesktopWindow(*hit[0]), hit[1]) if hit is not None else None


class PointerTravel:
    """Keep interpolation state for one approved pointer movement."""

    __slots__ = ("_route",)
    _route: _native._PointerTravel

    @staticmethod
    def advance(travel: PointerTravel, point: _Point) -> bool:
        """Advance one frame. True means the input driver can check the destination."""
        if not hasattr(travel, "_route"):
            travel._route = _host()._PointerTravel()
        return travel._route.advance(point)


class PointerHold:
    """Keep a long press on its writer thread. Exiting a with block releases it."""

    __slots__ = ("_guard",)
    _guard: _native._PointerHold

    @classmethod
    def _wrap(cls, guard: _native._PointerHold) -> PointerHold:
        hold = cls()
        hold._guard = guard
        return hold

    @classmethod
    def from_release(cls, point: _Point, pid: int, release: Callable[[], None]) -> PointerHold:
        """Supervise an external driver's press. The callback must release it once."""
        return cls._wrap(_host()._PointerHold.from_release(point, pid, release))

    def poll(self) -> bool:
        """Release when complete or interrupted. A target change raises after release."""
        return self._guard.poll()

    def __enter__(self) -> PointerHold:
        return self

    def __exit__(self, *exc: object) -> None:
        self._guard.release()


class ForegroundInput:
    """A single supervised gesture. Construct with Click(point), Text(text), etc."""

    __slots__ = ("_kind", "_args")
    _kind: str
    _args: object

    @classmethod
    def _input(cls, kind: str, args: object) -> ForegroundInput:
        action = cls()
        action._kind = kind
        action._args = args
        return action

    @classmethod
    def Move(cls, point: _Point) -> ForegroundInput:
        return cls._input("Move", point)

    @classmethod
    def Click(cls, point: _Point) -> ForegroundInput:
        return cls._input("Click", point)

    @classmethod
    def RightClick(cls, point: _Point) -> ForegroundInput:
        return cls._input("RightClick", point)

    @classmethod
    def LongPress(cls, point: _Point) -> ForegroundInput:
        return cls._input("LongPress", point)

    @classmethod
    def DoubleClick(cls, point: _Point) -> ForegroundInput:
        return cls._input("DoubleClick", point)

    @classmethod
    def Scroll(cls, point: _Point, lines: int) -> ForegroundInput:
        """Positive lines scroll down."""
        return cls._input("Scroll", (point, lines))

    @classmethod
    def Press(cls, key: str, modifiers: Sequence[str]) -> ForegroundInput:
        return cls._input("Press", (key, tuple(modifiers)))

    @classmethod
    def Text(cls, text: str) -> ForegroundInput:
        return cls._input("Text", text)

    @staticmethod
    def foreground_pid() -> int | None:
        """Identify the external foreground process for capture and dispatch."""
        return _host()._foreground_pid()

    @staticmethod
    def check_ready(pid: int, at: _Point | None) -> _Point:
        """Check foreground identity, input interference and optional pointer location."""
        return _host()._check_ready(pid, at)

    def send(self, pid: int, still_target: Callable[[], bool]) -> None:
        """Block until completion. The synchronous target check may run repeatedly."""
        _host()._foreground_input(self._kind, self._args, pid, still_target, True)

    def begin(self, pid: int, still_target: Callable[[], bool]) -> PointerHold | None:
        """Start a gesture and return a guard only for a long press."""
        guard = _host()._foreground_input(self._kind, self._args, pid, still_target, False)
        return PointerHold._wrap(guard) if guard is not None else None
