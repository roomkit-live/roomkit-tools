"""Adapt a native event stream to a RoomKit reported-event source."""

from __future__ import annotations

from collections.abc import AsyncIterator, Awaitable, Callable
from typing import TYPE_CHECKING, Any, Protocol

if TYPE_CHECKING:
    from roomkit.models import InboundMessage
    from roomkit.sources import SourceProvider


class _Events(Protocol):
    def __aiter__(self) -> AsyncIterator[dict[str, Any]]: ...
    def close(self) -> None: ...


type _OpenEvents = Callable[[], _Events | Awaitable[_Events]]
type _ToMessage = Callable[
    [dict[str, Any]], InboundMessage | None | Awaitable[InboundMessage | None]
]


def reported_events(
    name: str, open_events: _OpenEvents, *, to_message: _ToMessage | None = None
) -> SourceProvider:
    """Return a provider for `kit.attach_source(..., delivery=...)` in RoomKit 0.121.

    RoomKit opens a fresh stream on each start and restart. By default each
    observation becomes a normal-priority report, with its kind and JSON body.
    A host may supply a synchronous or asynchronous `to_message` returning a
    reported InboundMessage, or None to discard the observation before delivery.
    The caller chooses the room, recipients and timing through `delivery`.
    """
    from ._reported_events import _ReportedEvents

    return _ReportedEvents(name, open_events, to_message)
