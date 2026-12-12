"""Exercise DTMF, blind transfer, status and hangup on local SIP dialogs.

Three loopback endpoints stand in for the phone agent, the current peer and a
transfer destination. Only the peer calls the destination. No trunk is used.
"""

from __future__ import annotations

import asyncio
import socket
from contextlib import AsyncExitStack, ExitStack
from typing import Any

from aiortp import RTPSession
from aiosipua import CallSession, SipUAC, SipUAS, UdpSipTransport, build_sdp, notify_refer
from roomkit_tools import (
    AccessRefusedError,
    TelephonyBlindTransferTool,
    TelephonyGetCallStatusTool,
    TelephonyHangupTool,
    TelephonyScope,
    TelephonySendDtmfTool,
)

LOCAL = "127.0.0.1"
DESK = f"sip:desk@{LOCAL}"


def ports() -> tuple[int, ...]:
    """Select distinct local ports for signaling and media."""
    with ExitStack() as stack:
        selected = []
        while len(selected) < 6:
            sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
            sock.bind((LOCAL, 0))
            port = sock.getsockname()[1]
            if port % 2 == 0:
                selected.append(port)
        return tuple(selected)


def scope(request: str) -> TelephonyScope:
    return TelephonyScope("private", "phone-agent", request)


class Line:
    """Example backend for the controls of one already established dialog."""

    def __init__(self, uac: SipUAC, dialog: Any, media: RTPSession, peer: tuple[str, int]) -> None:
        self.uac = uac
        self.dialog = dialog
        self.media = media
        self.timestamp = 0
        self.peer = peer
        self.status = "answered"
        self.used: set[str] = set()
        self.pending = asyncio.Event()
        self.finished = asyncio.Event()
        self.lock = asyncio.Lock()

    def authorize(self, owner: TelephonyScope, call_id: str) -> None:
        if owner != scope(owner.request_id) or call_id != self.dialog.call_id:
            raise AccessRefusedError("Unknown call")
        if owner.request_id in self.used:
            raise AccessRefusedError("Request already handled")
        self.used.add(owner.request_id)

    def progress(self, call_id: str, code: int, _reason: str) -> None:
        if call_id != self.dialog.call_id or self.status != "transferring":
            return
        if code < 200:
            self.pending.set()
            return
        self.status = "transferred" if code < 300 else "transfer_failed"
        if self.status == "transferred":
            self.uac.send_bye(self.dialog, self.peer)
        self.finished.set()

    async def get_call_status(self, owner: TelephonyScope, *, call_id: str) -> dict:
        self.authorize(owner, call_id)
        return {"call_id": call_id, "status": self.status}

    async def send_dtmf(self, owner: TelephonyScope, *, call_id: str, digits: str) -> dict:
        async with self.lock:
            self.authorize(owner, call_id)
            if self.status != "answered":
                raise AccessRefusedError("No active call")
            for digit in digits:
                # One timestamp per event, even for repeated keys. PCMU clock is 8 kHz.
                self.media.send_dtmf(digit, duration_ms=100, timestamp=self.timestamp)
                self.timestamp += 1280
                await asyncio.sleep(0.16)
            return {"call_id": call_id, "sent_count": len(digits)}

    async def blind_transfer(
        self, owner: TelephonyScope, *, call_id: str, contact: str | None, phone_number: str | None
    ) -> dict:
        async with self.lock:
            self.authorize(owner, call_id)
            if self.status != "answered" or (contact, phone_number) != ("desk", None):
                raise AccessRefusedError("Transfer unavailable")
            self.status = "transferring"
            self.uac.send_refer(self.dialog, DESK, self.peer)
            return {"call_id": call_id, "status": self.status}

    async def hangup(self, owner: TelephonyScope, *, call_id: str) -> dict:
        async with self.lock:
            self.authorize(owner, call_id)
            if self.status in {"answered", "transfer_failed"}:
                self.uac.send_bye(self.dialog, self.peer)
                self.status = "ending"
            return {"call_id": call_id, "status": self.status}


async def check(*, busy: bool) -> None:
    first, second, third, local_rtp, peer_rtp, desk_rtp = ports()
    async with asyncio.timeout(8), AsyncExitStack() as stack:

        async def endpoint(port: int) -> tuple[SipUAC, SipUAS]:
            transport = UdpSipTransport(local_addr=(LOCAL, port))
            uac = SipUAC(transport)
            uas = SipUAS(transport, uac=uac)
            await uas.start()
            stack.push_async_callback(uas.stop)
            return uac, uas

        client, agent = await endpoint(first)
        peer_client, peer = await endpoint(second)
        _, desk = await endpoint(third)
        incoming = asyncio.get_running_loop().create_future()
        referred = asyncio.get_running_loop().create_future()
        ended = asyncio.Event()
        peer.on_invite = incoming.set_result
        peer.on_refer = lambda call, target: referred.set_result((call, target))
        peer.on_bye = lambda *_: ended.set()
        desk.on_invite = lambda call: (
            call.reject(486, "Busy Here")
            if busy
            else call.accept(build_sdp(LOCAL, desk_rtp, 0, "PCMU"))
        )

        outbound = client.send_invite(
            f"sip:agent@{LOCAL}",
            f"sip:peer@{LOCAL}",
            (LOCAL, second),
            build_sdp(LOCAL, local_rtp, 0, "PCMU"),
        )
        remote = await incoming
        receiver = CallSession(LOCAL, peer_rtp, remote.sdp_offer)
        await receiver.start()
        stack.push_async_callback(receiver.close)
        keys = []
        receiver.on_dtmf = lambda key, duration: keys.append(key)
        remote.accept(receiver.sdp_answer)
        await outbound.wait_answered()
        media = await RTPSession.create((LOCAL, local_rtp), (LOCAL, peer_rtp), payload_type=0)
        stack.push_async_callback(media.close)
        line = Line(client, outbound.dialog, media, (LOCAL, second))
        agent.on_transfer_progress = line.progress
        args = {"call_id": outbound.call_id}

        menu = TelephonySendDtmfTool(line)
        selection = {**args, "digits": "00*#"}
        tones = await menu.call(selection, scope=scope("menu"))
        assert keys == list("00*#") and tones["data"]["sent_count"] == 4
        # A repeated request or a different room must not operate this line.
        for caller in (scope("menu"), TelephonyScope("elsewhere", "phone-agent", "new")):
            try:
                await menu.call(selection, scope=caller)
            except AccessRefusedError:
                continue
            raise AssertionError("Unexpected DTMF submission")

        pending = await TelephonyBlindTransferTool(line).call(
            {**args, "contact": "desk"}, scope=scope("transfer")
        )
        assert pending["data"]["status"] == "transferring"
        call, target = await referred
        if target != DESK:
            raise ValueError("Unexpected transfer target")
        # The peer's 202 and provisional NOTIFY must leave the line intact.
        await line.pending.wait()
        assert line.status == "transferring" and not ended.is_set()
        # The receiving peer dials the local desk. Only its final response settles REFER.
        forwarded = peer_client.send_invite(
            f"sip:peer@{LOCAL}", DESK, (LOCAL, third), build_sdp(LOCAL, peer_rtp, 0, "PCMU")
        )
        try:
            await forwarded.wait_answered()
        except RuntimeError as error:
            if not str(error).startswith("Call rejected: 486 "):
                raise
            notify_refer(call, 486, "Busy Here")
        else:
            notify_refer(call, 200, "OK")
        await line.finished.wait()
        observed = await TelephonyGetCallStatusTool(line).call(args, scope=scope("read"))
        expected = "transfer_failed" if busy else "transferred"
        assert observed["data"]["status"] == expected
        if busy:
            assert not ended.is_set()
            result = await TelephonyHangupTool(line).call(args, scope=scope("end"))
            assert result["data"]["status"] == "ending"
        else:
            forwarded.hangup(peer_client)
        await ended.wait()
        assert keys == list("00*#")
        print(f"Local DTMF received in order · REFER → {expected} · BYE received")


async def main() -> None:
    await check(busy=False)
    await check(busy=True)


if __name__ == "__main__":
    asyncio.run(main())
