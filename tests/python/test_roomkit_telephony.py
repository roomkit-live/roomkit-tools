"""The scope belongs to RoomKit, including the per-operation request identifier."""

import unittest
from unittest.mock import AsyncMock

from roomkit.core.exceptions import ToolRefusedError, UnservedToolCallError
from roomkit.tools.context import ToolCallContext, tool_turn_context
from roomkit_tools import (
    AccessRefusedError,
    TelephonyBlindTransfer,
    TelephonyBlindTransferTool,
    TelephonyCall,
    TelephonyCallTool,
    TelephonyGetCallStatus,
    TelephonyGetCallStatusTool,
    TelephonyHangup,
    TelephonyHangupTool,
    TelephonyScope,
    TelephonySendDtmf,
    TelephonySendDtmfTool,
)


class RoomKitTelephonyTests(unittest.IsolatedAsyncioTestCase):
    async def test_declared_independently_and_refused_without_context(self):
        backend = AsyncMock()
        for adapter, tool in (
            (TelephonyCall, TelephonyCallTool),
            (TelephonyGetCallStatus, TelephonyGetCallStatusTool),
            (TelephonyHangup, TelephonyHangupTool),
            (TelephonySendDtmf, TelephonySendDtmfTool),
            (TelephonyBlindTransfer, TelephonyBlindTransferTool),
        ):
            wrapped = adapter(tool(backend))
            self.assertEqual(wrapped.definition["parameters"], tool.definition()["input_schema"])
            with self.assertRaises(ToolRefusedError):
                await wrapped.handler(tool.name, {})
            with self.assertRaises(UnservedToolCallError):
                await wrapped.handler("other", {})
        self.assertFalse(backend.mock_calls)

    async def test_owner_and_redacted_control(self):
        backend = AsyncMock()
        backend.send_dtmf.return_value = {"call_id": "line", "sent_count": 3}
        tool = TelephonySendDtmf(TelephonySendDtmfTool(backend))
        call = ToolCallContext(room_id="room", channel_id="ai", tool_call_id="key-request")
        keys = {"call_id": "line", "digits": "00#"}
        with tool_turn_context(room_id="room", call=call):
            with self.assertRaises(ToolRefusedError):
                await tool.handler("telephony_send_dtmf", {**keys, "request_id": "fake"})
            text = await tool.handler("telephony_send_dtmf", keys)
        self.assertEqual(text, "Submitted 3 of 3 DTMF keys.")
        self.assertEqual(call.structured_content, {"data": {"call_id": "line", "sent_count": 3}})
        backend.send_dtmf.assert_awaited_once_with(
            TelephonyScope("room", "ai", "key-request"), **keys
        )
        backend.blind_transfer.side_effect = AccessRefusedError("not the owner")
        transfer = TelephonyBlindTransfer(TelephonyBlindTransferTool(backend))
        foreign = ToolCallContext(room_id="other", channel_id="ai", tool_call_id="ref")
        with tool_turn_context(room_id="other", call=foreign), self.assertRaises(ToolRefusedError):
            await transfer.handler(
                "telephony_blind_transfer", {"call_id": "line", "contact": "desk"}
            )
        backend.blind_transfer.assert_awaited_once_with(
            TelephonyScope("other", "ai", "ref"), call_id="line", contact="desk", phone_number=None
        )
