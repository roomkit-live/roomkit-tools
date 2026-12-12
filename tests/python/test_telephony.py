"""The standalone Python tools use the same contracts and receipts as Rust."""

import asyncio
import json
import unittest
from pathlib import Path
from unittest.mock import AsyncMock

from roomkit_tools import (
    InvalidInputError,
    LimitExceededError,
    TelephonyBlindTransferTool,
    TelephonyCallTool,
    TelephonyGetCallStatusTool,
    TelephonyHangupTool,
    TelephonyScope,
    TelephonySendDtmfTool,
    ToolIOError,
    UnsupportedResourceError,
)

FIXTURE = (
    Path(__file__).resolve().parents[2]
    / "crates/roomkit-tools-telephony/tests/fixtures/operations.json"
)
SCOPE = TelephonyScope("room", "ai", "request")


class TelephonyTests(unittest.IsolatedAsyncioTestCase):
    async def test_shared_receipts_and_backend_arguments(self):
        tools = {
            "telephony_call": (TelephonyCallTool, "dial"),
            "telephony_get_call_status": (TelephonyGetCallStatusTool, "get_call_status"),
            "telephony_hangup": (TelephonyHangupTool, "hangup"),
            "telephony_send_dtmf": (TelephonySendDtmfTool, "send_dtmf"),
            "telephony_blind_transfer": (TelephonyBlindTransferTool, "blind_transfer"),
        }
        for case in json.loads(FIXTURE.read_text()):
            with self.subTest(name=case["name"]):
                cls, method = tools.pop(case["name"])
                backend = AsyncMock()
                execute = getattr(backend, method)
                execute.return_value = case["data"]
                self.assertEqual(cls.definition()["name"], case["name"])
                result = await cls(backend).call(case["input"], scope=SCOPE)
                self.assertEqual(result, {"data": case["data"], "text": case["text"]})
                expected = case["input"]
                if method in ("dial", "blind_transfer"):
                    expected = {"contact": None, "phone_number": None, **expected}
                execute.assert_awaited_once_with(SCOPE, **expected)
        self.assertFalse(tools)

    async def test_refuse_ambiguous_unsafe_or_injected_destinations_before_dispatch(self):
        backend = AsyncMock()
        for destination in (
            {},
            {"contact": " "},
            {"contact": "x", "phone_number": "+123"},
            {"contact": "sip:a@example.test"},
            {"contact": "x\nY"},
            {"phone_number": "123"},
            {"phone_number": "+0123"},
            {"phone_number": "+1١"},
            {"phone_number": "+1234567890123456"},
            {"phone_number": "+123;ext=5"},
            {"phone_number": "+123\r\n"},
            {"phone_number": 123},
            {"contact": "\ud800"},
            {"contact": "x", "room_id": "other"},
            {"contact": "x", "trunk": "line"},
        ):
            with self.assertRaises(InvalidInputError):
                await TelephonyCallTool(backend).call(dict(destination, goal="Ask"), scope=SCOPE)
            with self.assertRaises(InvalidInputError):
                await TelephonyBlindTransferTool(backend).call(
                    dict(destination, call_id="a"), scope=SCOPE
                )
        with self.assertRaises(LimitExceededError):
            await TelephonyCallTool(backend).call({"contact": "x", "goal": "é" * 1025}, scope=SCOPE)
        with self.assertRaises(InvalidInputError):
            await TelephonyBlindTransferTool(backend).call(
                {"call_id": "a", "contact": "x", "attended": True}, scope=SCOPE
            )
        with self.assertRaises(InvalidInputError):
            await TelephonyHangupTool(backend).call({"call_id": "a"}, scope=None)
        for field in ("", " ", "\ud800", None):
            with self.assertRaises(InvalidInputError):
                TelephonyScope("room", "caller", field)
        self.assertFalse(backend.mock_calls)

    async def test_only_valid_keys_and_no_reflection(self):
        backend = AsyncMock()
        tool = TelephonySendDtmfTool(backend)
        for keys in ("", "1,0", "1234x", " 0", "١", "0\n", 234, "1" * 33):
            with self.assertRaises((InvalidInputError, LimitExceededError)) as caught:
                await tool.call({"call_id": "a", "digits": keys}, scope=SCOPE)
            self.assertNotIn("1234", str(caught.exception))
        backend.send_dtmf.assert_not_awaited()
        backend.send_dtmf.return_value = {"call_id": "a", "sent_count": 2}
        result = await tool.call({"call_id": "a", "digits": "7249"}, scope=SCOPE)
        self.assertEqual(result["text"], "Submitted 2 of 4 DTMF keys.")
        self.assertNotIn("7249", str(result))
        self.assertEqual(backend.send_dtmf.await_count, 1)

    async def test_reject_inconsistent_or_foreign_results_without_retry(self):
        backend = AsyncMock()
        for cls, method, args, receipt in [
            (TelephonyHangupTool, "hangup", {}, {"status": "answered"}),
            (
                TelephonyCallTool,
                "dial",
                {"goal": "Ask", "contact": "x"},
                {"status": "ringing", "reply": "yes"},
            ),
            (
                TelephonyBlindTransferTool,
                "blind_transfer",
                {"contact": "x"},
                {"status": "completed"},
            ),
            (TelephonySendDtmfTool, "send_dtmf", {"digits": "1"}, {"sent_count": 2}),
            (
                TelephonySendDtmfTool,
                "send_dtmf",
                {"digits": "1"},
                {"sent_count": 1, "digits": "secret"},
            ),
            (
                TelephonyGetCallStatusTool,
                "get_call_status",
                {},
                {"call_id": "other", "status": "failed"},
            ),
            (TelephonyGetCallStatusTool, "get_call_status", {}, {"status": "secret"}),
            (
                TelephonyGetCallStatusTool,
                "get_call_status",
                {},
                {"status": "completed", "reply": "x" * 4097},
            ),
        ]:
            action = AsyncMock(return_value={"call_id": "a", **receipt})
            setattr(backend, method, action)
            with self.assertRaises(ToolIOError) as caught:
                await cls(backend).call(
                    args if method == "dial" else {"call_id": "a", **args}, scope=SCOPE
                )
            self.assertNotIn("secret", str(caught.exception))
            action.assert_awaited_once()

    async def test_missing_controls_and_cancellation(self):
        with self.assertRaises(UnsupportedResourceError):
            await TelephonyBlindTransferTool(object()).call(
                {"call_id": "a", "contact": "x"}, scope=SCOPE
            )
        backend = AsyncMock()
        backend.send_dtmf.side_effect = asyncio.CancelledError
        with self.assertRaises(asyncio.CancelledError):
            await TelephonySendDtmfTool(backend).call({"call_id": "a", "digits": "8"}, scope=SCOPE)
        backend.send_dtmf.assert_awaited_once()
