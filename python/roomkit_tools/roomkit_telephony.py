"""Run outbound calls on RoomKit SIP with a fresh, host-built voice agent per call.

The host resolves and approves destinations, supplies the configured SIP line
and owns delivery to the originating conversation. Each line belongs exclusively
to one call. No SIP listener or model starts when tools are registered.
"""

from __future__ import annotations

import asyncio
import logging
import unicodedata
from collections.abc import Awaitable, Callable
from contextlib import AbstractAsyncContextManager, AsyncExitStack
from contextvars import Context
from dataclasses import dataclass, field
from typing import Any
from uuid import uuid4

from ._native import (
    AccessRefusedError,
    InvalidInputError,
    LimitExceededError,
    UnsupportedResourceError,
)
from .telephony import TelephonyScope

__all__ = ["RoomKitTelephonyBackend"]


@dataclass
class _Call:
    owner: TelephonyScope
    goal: str = field(repr=False)
    id: str = field(default_factory=lambda: uuid4().hex)
    status: str = "accepted"
    cleaning: bool = False
    reply: str | None = field(default=None, repr=False)
    line: Any = field(default=None, repr=False)
    session: Any = field(default=None, repr=False)
    worker: asyncio.Task[None] | None = None
    control: asyncio.Lock = field(default_factory=asyncio.Lock)
    ended: asyncio.Event = field(default_factory=asyncio.Event)
    transfer: asyncio.Task[None] | None = None

    def info(self) -> dict[str, Any]:
        return {"call_id": self.id, "status": self.status, "reply": self.reply}

    def connected(self) -> bool:
        return self.session is not None and self.line.get_session(self.session.id) is not None


_Agent = Callable[[Any], Awaitable[str | None]]


class RoomKitTelephonyBackend:
    """One conversation, one active call at a time, bounded in-memory results.

    create_line() returns a fresh SIPVoiceBackend and its dial options.
    authorize(scope, action, contact, phone_number, goal) returns the approved
    SIP URI or raises AccessRefusedError. create_voice_agent receives the
    original scope, call ID, goal and fresh SIP backend. Entering its context
    prepares the providers before dialing. The yielded callable runs on the
    answered VoiceSession and returns a final reply, or None without an answer.
    Use async with, or await close() at the end of the originating session.
    """

    def __init__(
        self,
        *,
        room_id: str,
        create_line: Callable[[], Awaitable[tuple[Any, dict[str, Any]]]],
        authorize: Callable[[TelephonyScope, str, str | None, str | None, str], Awaitable[str]],
        create_voice_agent: Callable[
            [TelephonyScope, str, str, Any], AbstractAsyncContextManager[_Agent]
        ],
        on_result: Callable[[TelephonyScope, dict[str, Any]], Awaitable[None]],
        ring_timeout: float = 30,
        max_duration: float = 300,
        transfers: bool = False,
    ) -> None:
        if not room_id or not 0 < ring_timeout <= 120 or not 0 < max_duration <= 3600:
            raise InvalidInputError("Invalid voice call limits or room")
        self._room = room_id
        self._line = create_line
        self._authorize = authorize
        self._agent = create_voice_agent
        self._report = on_result
        self._ring = ring_timeout
        self._duration = max_duration
        self._transfers = transfers
        self._calls: dict[str, _Call] = {}
        self._requests: set[tuple[str, str]] = set()
        self._active: _Call | None = None
        self._closed = False
        self._workers: set[asyncio.Task[None]] = set()

    def _claim(self, scope: TelephonyScope) -> None:
        key = scope.caller_id, scope.request_id
        if self._closed or scope.room_id != self._room or key in self._requests:
            raise AccessRefusedError("Unavailable or repeated telephone request")
        if len(self._requests) >= 1024:
            raise LimitExceededError("Telephone operation limit reached")
        self._requests.add(key)

    def _lookup(self, scope: TelephonyScope, call_id: str) -> _Call:
        call = self._calls.get(call_id)
        if (
            self._closed
            or scope.room_id != self._room
            or call is None
            or scope.caller_id != call.owner.caller_id
        ):
            raise AccessRefusedError("Unknown call")
        return call

    async def dial(
        self, scope: TelephonyScope, *, contact: str | None, phone_number: str | None, goal: str
    ) -> dict[str, Any]:
        self._claim(scope)
        if self._active is not None:
            raise AccessRefusedError("A call is already in progress")
        if len(self._calls) >= 64:
            raise LimitExceededError("Call limit reached for this conversation")
        call = self._active = _Call(scope, goal)
        try:
            target = await self._authorize(scope, "dial", contact, phone_number, goal)
            if not target or self._closed:
                raise AccessRefusedError("Call not approved")
            self._calls[call.id] = call
            worker = asyncio.create_task(self._run(call, target), context=Context())
            call.worker = worker
            self._workers.add(worker)
            worker.add_done_callback(self._workers.discard)
            return call.info()
        finally:
            if call.worker is None:
                self._active = None

    async def get_call_status(self, scope: TelephonyScope, *, call_id: str) -> dict[str, Any]:
        return self._lookup(scope, call_id).info()

    async def hangup(self, scope: TelephonyScope, *, call_id: str) -> dict[str, Any]:
        call = self._lookup(scope, call_id)
        if call is self._active and (call.cleaning or call.ended.is_set()):
            if call.status in {"answered", "transfer_failed", "transferring", "dialing"}:
                # The final reply may still be pending while the SIP leg closes.
                return {**call.info(), "status": "ending"}
        elif call is self._active:
            self._claim(scope)
            call.status = "ending"
            call.ended.set()
        return call.info()

    async def send_dtmf(
        self, scope: TelephonyScope, *, call_id: str, digits: str
    ) -> dict[str, Any]:
        call = self._lookup(scope, call_id)
        self._claim(scope)
        async with call.control:
            if call.status not in {"answered", "transfer_failed"} or not call.connected():
                raise AccessRefusedError("Call is not connected")
            # Keep the line serialized if a model stops waiting mid-sequence.
            tones = asyncio.create_task(self._send_digits(call, digits), context=Context())
            try:
                sent = await asyncio.shield(tones)
            except asyncio.CancelledError:
                await asyncio.gather(tones, return_exceptions=True)
                raise
            return {"call_id": call.id, "sent_count": sent}

    @staticmethod
    async def _send_digits(call: _Call, digits: str) -> int:
        sent = 0
        for digit in digits:
            if call.ended.is_set() or call.cleaning or not call.connected():
                break
            call.line.send_dtmf(call.session, digit, duration_ms=100)
            sent += 1
            await asyncio.sleep(0.15)
        return sent

    async def blind_transfer(
        self, scope: TelephonyScope, *, call_id: str, contact: str | None, phone_number: str | None
    ) -> dict[str, Any]:
        call = self._lookup(scope, call_id)
        if not self._transfers or not callable(getattr(call.line, "blind_transfer", None)):
            raise UnsupportedResourceError("Blind transfer is unavailable")
        self._claim(scope)
        async with call.control:
            if call.status != "answered" or not call.connected():
                raise AccessRefusedError("Call is not connected")
            target = await self._authorize(scope, "transfer", contact, phone_number, call.goal)
            if (
                not target
                or self._closed
                or call.ended.is_set()
                or call.cleaning
                or not call.connected()
            ):
                raise AccessRefusedError("Transfer not available")
            call.status = "transferring"
            call.transfer = asyncio.create_task(self._transfer(call, target), context=Context())
            return call.info()

    async def _transfer(self, call: _Call, target: str) -> None:
        try:
            code = await call.line.blind_transfer(call.session, target)
        except Exception:
            code = None
        if call.status != "transferring":
            return
        if code is None:
            call.status = "unknown"
        elif 200 <= code < 300:
            call.status = "transferred"
            call.ended.set()
        else:
            call.status = "transfer_failed"

    async def _conversation(self, call: _Call, target: str) -> str | None:
        async with AsyncExitStack() as stack:
            if call.ended.is_set():
                return None
            line, options = await self._line()
            call.line = line
            stack.push_async_callback(line.close)
            line.set_invite_filter(lambda _: (403, "Forbidden"))
            run = await stack.enter_async_context(self._agent(call.owner, call.id, call.goal, line))
            await line.start()
            line.on_call_disconnected(lambda _: call.ended.set())
            if call.ended.is_set():
                return None
            call.status = "dialing"
            try:
                call.session = await line.dial(
                    **options,
                    to_uri=target,
                    room_id=call.id,
                    channel_id="phone",
                    timeout=self._ring,
                )
            except TimeoutError:
                call.status = "no_answer"
                return None
            except RuntimeError as exc:
                if str(exc).startswith("Call rejected: "):
                    call.status = (
                        "busy" if str(exc).startswith("Call rejected: 486 ") else "rejected"
                    )
                    return None
                raise
            stack.push_async_callback(self._disconnect, call)
            if call.ended.is_set():
                return None
            call.status = "answered"
            try:
                async with asyncio.timeout(self._duration):
                    return await run(call.session)
            finally:
                call.cleaning = True

    async def _disconnect(self, call: _Call) -> None:
        if call.transfer is not None:
            call.transfer.cancel()
            await asyncio.gather(call.transfer, return_exceptions=True)
        if call.connected():
            await call.line.disconnect(call.session)

    async def _run(self, call: _Call, target: str) -> None:
        work = asyncio.create_task(self._conversation(call, target))
        stop = asyncio.create_task(call.ended.wait())
        try:
            await asyncio.wait((work, stop), return_when=asyncio.FIRST_COMPLETED)
            if not work.done() and not call.cleaning:
                work.cancel()
            result = (await asyncio.gather(work, return_exceptions=True))[0]
            if call.status == "ending":
                call.status = "cancelled"
            elif call.status == "transferring":
                call.status = "unknown"
            elif call.status not in {"busy", "no_answer", "rejected", "transferred", "unknown"}:
                reply = " ".join(result.split()) if isinstance(result, str) else ""
                if (
                    reply
                    and not any(unicodedata.category(c) in {"Cc", "Cs"} for c in reply)
                    and len(reply.encode()) <= 4096
                ):
                    call.reply = reply
                    call.status = "completed"
                elif result is None or isinstance(result, (TimeoutError, asyncio.CancelledError)):
                    call.status = "no_reply" if call.session is not None else "failed"
                else:
                    logging.getLogger(__name__).warning(
                        "Phone session failed (%s)", type(result).__name__
                    )
                    call.status = "failed"
        finally:
            stop.cancel()
            await asyncio.gather(stop, return_exceptions=True)
            self._active = None
            call.worker = None
            call.session = call.line = None
            call.transfer = None
            call.goal = ""
        if not self._closed:
            # Delivery failure must not change the call outcome or cause a second dial.
            try:
                async with asyncio.timeout(15):
                    await self._report(call.owner, call.info())
            except Exception as exc:
                logging.getLogger(__name__).warning(
                    "Phone report delivery failed (%s)", type(exc).__name__
                )

    async def close(self) -> None:
        """Stop active work and wait for SIP cleanup before dropping the registry."""
        self._closed = True
        if self._active is not None:
            self._active.ended.set()
        if self._workers:
            await asyncio.gather(*self._workers, return_exceptions=True)
        self._calls.clear()
        self._requests.clear()

    async def __aenter__(self) -> RoomKitTelephonyBackend:
        return self

    async def __aexit__(self, *_: object) -> None:
        await self.close()
