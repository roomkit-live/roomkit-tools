"""Call lifecycle and isolation without a SIP installation or network access."""

import asyncio
import unittest
from contextlib import asynccontextmanager
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock

from roomkit_tools import (
    AccessRefusedError,
    TelephonyCallTool,
    TelephonyGetCallStatusTool,
    TelephonyHangupTool,
    TelephonyScope,
    TelephonySendDtmfTool,
)
from roomkit_tools.roomkit_telephony import RoomKitTelephonyBackend


def scope(request="start", *, room="private", caller="ai"):
    return TelephonyScope(room, caller, request)


class BackendTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.session = SimpleNamespace(id="leg")
        self.line = Mock(
            start=AsyncMock(),
            dial=AsyncMock(return_value=self.session),
            disconnect=AsyncMock(),
            close=AsyncMock(),
        )
        self.prepared = asyncio.Event()
        self.answered = asyncio.Event()
        self.reply = asyncio.get_running_loop().create_future()
        self.result = asyncio.get_running_loop().create_future()
        self.create = AsyncMock(return_value=(self.line, {}))
        self.authorize = AsyncMock(return_value="sip:101@localhost")
        self.backend = RoomKitTelephonyBackend(
            room_id="private",
            create_line=self.create,
            authorize=self.authorize,
            create_voice_agent=self.agent,
            on_result=self.report,
        )
        self.addAsyncCleanup(self.backend.close)

    @asynccontextmanager
    async def agent(self, owner, call_id, goal, line):
        self.line.dial.assert_not_called()
        self.prepared.set()

        async def talk(session):
            self.assertIs(session, self.session)
            self.answered.set()
            return await self.reply

        yield talk

    async def report(self, owner, info):
        self.line.close.assert_awaited_once()
        self.assertEqual(owner, scope())
        self.result.set_result(info)

    async def start(self, owner=None):
        call = await TelephonyCallTool(self.backend).call(
            {"contact": "Marie", "goal": "Ask about Friday"}, scope=owner or scope()
        )
        self.assertEqual(call["data"]["status"], "accepted")
        return {"call_id": call["data"]["call_id"]}

    async def test_isolated_call_and_retained_result(self):
        args = await self.start()
        await asyncio.wait_for(self.answered.wait(), 1)
        self.authorize.assert_awaited_once_with(scope(), "dial", "Marie", None, "Ask about Friday")
        self.assertEqual(self.line.set_invite_filter.call_args.args[0](None)[0], 403)
        for other in (scope(caller="other"), scope(room="other")):
            with self.assertRaises(AccessRefusedError):
                await TelephonyHangupTool(self.backend).call(args, scope=other)
        with self.assertRaises(AccessRefusedError):
            await self.start(scope("overlap"))
        self.reply.set_result("Friday at three")
        report = await asyncio.wait_for(self.result, 1)
        self.assertEqual(report, {**args, "status": "completed", "reply": "Friday at three"})
        self.line.disconnect.assert_awaited_once_with(self.session)
        state = await TelephonyGetCallStatusTool(self.backend).call(args, scope=scope("read"))
        self.assertEqual(state["data"], report)
        with self.assertRaises(AccessRefusedError):
            await self.start()
        self.create.assert_awaited_once()

    async def test_rejected_approval_not_replayed(self):
        self.authorize.side_effect = AccessRefusedError("Declined")
        for _ in range(2):
            with self.assertRaises(AccessRefusedError):
                await self.start()
        self.authorize.assert_awaited_once()
        self.create.assert_not_called()

    async def test_preparation_failure_never_invites(self):
        self.backend._agent = Mock(side_effect=RuntimeError("No voice configured"))
        await self.start()
        report = await asyncio.wait_for(self.result, 1)
        self.assertEqual(report["status"], "failed")
        self.line.dial.assert_not_called()
        self.line.close.assert_awaited_once()

    async def test_hangup_while_ringing(self):
        ringing = asyncio.Event()

        async def ring(**kwargs):
            ringing.set()
            await asyncio.Future()

        self.line.dial.side_effect = ring
        args = await self.start()
        await asyncio.wait_for(ringing.wait(), 1)
        self.assertTrue(self.prepared.is_set())
        ending = await TelephonyHangupTool(self.backend).call(args, scope=scope("stop"))
        self.assertEqual(ending["data"]["status"], "ending")
        report = await asyncio.wait_for(self.result, 1)
        self.assertEqual(report["status"], "cancelled")
        self.line.disconnect.assert_not_called()
        self.assertFalse(self.answered.is_set())

    async def test_disconnect_stops_menu_and_duplicate_is_denied(self):
        args = await self.start()
        await asyncio.wait_for(self.answered.wait(), 1)
        disconnected = self.line.on_call_disconnected.call_args.args[0]
        self.line.send_dtmf.side_effect = lambda *a, **kw: disconnected(self.session)
        menu = TelephonySendDtmfTool(self.backend)
        params = {**args, "digits": "12"}
        receipt = await menu.call(params, scope=scope("keys"))
        self.assertEqual(receipt["data"]["sent_count"], 1)
        with self.assertRaises(AccessRefusedError):
            await menu.call(params, scope=scope("keys"))
        self.line.send_dtmf.assert_called_once()
        report = await asyncio.wait_for(self.result, 1)
        self.assertEqual(report["status"], "no_reply")

    async def test_session_close_ends_call_without_reporting_to_next_session(self):
        args = await self.start()
        await asyncio.wait_for(self.answered.wait(), 1)
        await asyncio.wait_for(self.backend.close(), 1)
        self.line.close.assert_awaited_once()
        self.line.disconnect.assert_awaited_once()
        self.assertFalse(self.result.done())
        with self.assertRaises(AccessRefusedError):
            await self.backend.get_call_status(scope(), **args)

    async def test_hangup_during_disconnect_preserves_reply(self):
        closing = asyncio.Event()
        release = asyncio.Event()

        async def disconnect(session):
            closing.set()
            await release.wait()

        self.line.disconnect.side_effect = disconnect
        args = await self.start()
        self.reply.set_result("Friday")
        await asyncio.wait_for(closing.wait(), 1)
        try:
            ending = await TelephonyHangupTool(self.backend).call(args, scope=scope("stop"))
            self.assertEqual(ending["data"]["status"], "ending")
        finally:
            release.set()
        report = await asyncio.wait_for(self.result, 1)
        self.assertEqual(report["reply"], "Friday")

    async def test_cancelled_waiter_does_not_split_or_replay_dtmf(self):
        args = await self.start()
        await asyncio.wait_for(self.answered.wait(), 1)
        started = asyncio.Event()
        self.line.send_dtmf.side_effect = lambda *a, **kw: started.set()
        menu = TelephonySendDtmfTool(self.backend)
        params = {**args, "digits": "00"}
        waiter = asyncio.create_task(menu.call(params, scope=scope("menu")))
        await asyncio.wait_for(started.wait(), 1)
        waiter.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await waiter
        with self.assertRaises(AccessRefusedError):
            await menu.call(params, scope=scope("menu"))
        self.assertEqual(self.line.send_dtmf.call_count, 2)
