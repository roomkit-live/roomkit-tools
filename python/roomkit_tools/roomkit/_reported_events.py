"""Loaded only when a host asks for RoomKit's reported-event protocol."""

from __future__ import annotations

import inspect
import json
from typing import Any

from roomkit import models
from roomkit.models import InboundMessage, TextContent
from roomkit.sources import BaseSourceProvider, EmitCallback, SourceStatus

from .events import _Events, _OpenEvents, _ToMessage

if not hasattr(models, "EventReport"):
    raise ImportError("reported_events requires RoomKit Python 0.121 or later for event reports")


class _ReportedEvents(BaseSourceProvider):
    def __init__(self, name: str, open_events: _OpenEvents, to_message: _ToMessage | None) -> None:
        super().__init__()
        self._name = name
        self._open_events = open_events
        self._to_message = self._default_message if to_message is None else to_message
        self._running = False
        self._events: _Events | None = None

    @property
    def name(self) -> str:
        return self._name

    def _default_message(self, event: dict[str, Any]) -> InboundMessage:
        return InboundMessage(
            channel_id=self.name,
            sender_id=self.name,
            content=TextContent(body=json.dumps(event, ensure_ascii=True)),
            report=models.EventReport(source=self.name, kind=event["kind"]),
            metadata={"observation": event},
        )

    async def start(self, emit: EmitCallback) -> None:
        if self._running:
            raise RuntimeError("This event source already has an active run")
        self._running = True
        try:
            self._reset_stop()
            self._set_status(SourceStatus.CONNECTING)
            opened = self._open_events()
            self._events = await opened if inspect.isawaitable(opened) else opened
            if self._should_stop():
                return
            self._set_status(SourceStatus.CONNECTED)
            async for event in self._events:
                if self._should_stop():
                    break
                result = self._to_message(event)
                message = await result if inspect.isawaitable(result) else result
                if self._should_stop():
                    break
                if message is None:
                    continue
                if not isinstance(message, InboundMessage) or message.report is None:
                    raise TypeError(
                        "to_message must return an InboundMessage with a report, or None"
                    )
                self._record_message()
                await emit(message)
            self._set_status(SourceStatus.STOPPED)
        finally:
            self._running = False
            self._close_stream()

    def _close_stream(self) -> None:
        events, self._events = self._events, None
        if events is not None:
            events.close()

    async def stop(self) -> None:
        await super().stop()
        self._close_stream()
