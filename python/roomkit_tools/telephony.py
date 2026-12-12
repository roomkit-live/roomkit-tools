"""Phone tools backed by a host-owned call registry and the native Rust contracts."""

from __future__ import annotations

import json
from dataclasses import dataclass
from typing import Any, ClassVar, Protocol

from ._native import (
    InvalidInputError,
    ToolIOError,
    UnsupportedResourceError,
    _TelephonyRequest,
)


@dataclass(frozen=True)
class TelephonyScope:
    """Trusted owner (room and agent) and a distinct request ID for each operation."""

    room_id: str
    caller_id: str
    request_id: str

    def __post_init__(self) -> None:
        try:
            _TelephonyRequest.validate_scope(self.room_id, self.caller_id, self.request_id)
        except (TypeError, UnicodeError):
            raise InvalidInputError("telephony scope requires Unicode identifiers") from None


class TelephonyBackend(Protocol):
    """The application owns calls, authorization, destination policy and cleanup.

    Deduplicate requests within the owner scope. Resolve contacts on both dial
    and transfer. Check the owner and line state atomically with each control.
    Keep submitted operations alive if the caller stops waiting. Never log keys
    or return secrets in receipts or errors. Unsupported controls must fail.
    """

    async def dial(
        self, scope: TelephonyScope, *, contact: str | None, phone_number: str | None, goal: str
    ) -> dict[str, Any]: ...

    async def get_call_status(self, scope: TelephonyScope, *, call_id: str) -> dict[str, Any]: ...

    async def hangup(self, scope: TelephonyScope, *, call_id: str) -> dict[str, Any]: ...

    async def send_dtmf(
        self, scope: TelephonyScope, *, call_id: str, digits: str
    ) -> dict[str, Any]:
        """Send the sequence in order at host pacing, returning the submitted count."""
        raise UnsupportedResourceError("DTMF is unavailable")

    async def blind_transfer(
        self, scope: TelephonyScope, *, call_id: str, contact: str | None, phone_number: str | None
    ) -> dict[str, Any]:
        """Keep the call pending until a final transfer outcome is known."""
        raise UnsupportedResourceError("blind transfer is unavailable")


def _encode(data: dict[str, Any]) -> str:
    if not isinstance(data, dict):
        raise TypeError
    return json.dumps(data, ensure_ascii=False, allow_nan=False, separators=(",", ":"))


class _TelephonyTool:
    name: ClassVar[str]
    method: ClassVar[str]

    def __init__(self, backend: TelephonyBackend) -> None:
        self._backend = backend

    @classmethod
    def definition(cls) -> dict[str, Any]:
        """Schemas shared by Rust, Python and their RoomKit adapters."""
        return json.loads(_TelephonyRequest.definition_json(cls.name))

    async def call(self, arguments: dict[str, Any], *, scope: TelephonyScope) -> dict[str, Any]:
        """Validate before dispatch, then check the receipt against the original request."""
        if not isinstance(scope, TelephonyScope):
            raise InvalidInputError("a host-supplied TelephonyScope is required")
        try:
            request = _TelephonyRequest(self.name, _encode(arguments))
        except (TypeError, ValueError, RecursionError):
            raise InvalidInputError("invalid telephony arguments") from None
        method = getattr(self._backend, self.method, None)
        if method is None:
            raise UnsupportedResourceError(f"backend does not support {self.name}")
        result = await method(scope, **json.loads(request.arguments))
        try:
            return json.loads(request.output_json(_encode(result)))
        except (TypeError, ValueError, RecursionError):
            raise ToolIOError(
                "Unable to verify telephony receipt. Check call status before any further action"
            ) from None


class TelephonyCallTool(_TelephonyTool):
    """Request an outbound call to a contact or international number."""

    name = "telephony_call"
    method = "dial"


class TelephonyGetCallStatusTool(_TelephonyTool):
    """Check the line state and any retained final answer."""

    name = "telephony_get_call_status"
    method = "get_call_status"


class TelephonyHangupTool(_TelephonyTool):
    """Cancel a pending dial or end an owned call."""

    name = "telephony_hangup"
    method = "hangup"


class TelephonySendDtmfTool(_TelephonyTool):
    """Send ordered telephone menu keys on an answered call."""

    name = "telephony_send_dtmf"
    method = "send_dtmf"


class TelephonyBlindTransferTool(_TelephonyTool):
    """Request a direct transfer without consultation."""

    name = "telephony_blind_transfer"
    method = "blind_transfer"
