"""RoomKit telephone adapters scoped by the invoking room, agent and request."""

from __future__ import annotations

from typing import Any

from ..telephony import (
    TelephonyBlindTransferTool,
    TelephonyCallTool,
    TelephonyGetCallStatusTool,
    TelephonyHangupTool,
    TelephonyScope,
    TelephonySendDtmfTool,
)
from ._adapter import _ToolAdapter, _trusted_caller


class _PhoneAdapter[T](_ToolAdapter[T]):
    async def _call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        from roomkit.core.exceptions import ToolRefusedError
        from roomkit.tools.context import current_tool_call

        room, actor = _trusted_caller("telephony")
        call = current_tool_call()
        if call is None or not call.tool_call_id:
            raise ToolRefusedError("telephony requires a tool call identifier")
        scope = TelephonyScope(room, actor, call.tool_call_id)
        return await self._tool.call(arguments, scope=scope)


class TelephonyCall(_PhoneAdapter[TelephonyCallTool]):
    """Select outbound calls for this agent."""

    _tool_type = TelephonyCallTool


class TelephonyGetCallStatus(_PhoneAdapter[TelephonyGetCallStatusTool]):
    """Select call status queries for this agent."""

    _tool_type = TelephonyGetCallStatusTool


class TelephonyHangup(_PhoneAdapter[TelephonyHangupTool]):
    """Select hangup for this agent."""

    _tool_type = TelephonyHangupTool


class TelephonySendDtmf(_PhoneAdapter[TelephonySendDtmfTool]):
    """Select DTMF for this agent."""

    _tool_type = TelephonySendDtmfTool


class TelephonyBlindTransfer(_PhoneAdapter[TelephonyBlindTransferTool]):
    """Select blind transfers for this agent."""

    _tool_type = TelephonyBlindTransferTool
