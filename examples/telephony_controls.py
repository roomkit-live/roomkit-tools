"""Exercise DTMF, blind transfer, status and hangup on local SIP dialogs.

Three loopback endpoints stand in for the phone agent, the current peer and a
transfer destination. Only the peer calls the destination. No trunk is used.
"""

from __future__ import annotations

import asyncio
import socket
from contextlib import AsyncExitStack, ExitStack, asynccontextmanager

from aiosipua import CallSession, SipUAC, SipUAS, UdpSipTransport, build_sdp, notify_refer
from roomkit.voice.backends import SIPVoiceBackend
from roomkit_tools import (
    AccessRefusedError,
    TelephonyBlindTransferTool,
    TelephonyCallTool,
    TelephonyGetCallStatusTool,
    TelephonyHangupTool,
    TelephonyScope,
    TelephonySendDtmfTool,
)
from roomkit_tools.roomkit_telephony import RoomKitTelephonyBackend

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

        answered = asyncio.Event()
        result = asyncio.get_running_loop().create_future()

        async def create_line():
            sip = SIPVoiceBackend(
                local_sip_addr=(LOCAL, first),
                local_rtp_ip=LOCAL,
                rtp_port_start=local_rtp,
                rtp_port_end=local_rtp + 2,
            )
            if not hasattr(sip, "blind_transfer"):
                raise RuntimeError("Use the RoomKit checkout with SIP REFER support")
            return sip, {"from_uri": f"sip:agent@{LOCAL}", "proxy_addr": (LOCAL, second)}

        async def authorize(owner, action, contact, phone_number, goal):
            if owner != scope(owner.request_id) or phone_number is not None:
                raise AccessRefusedError("Unexpected caller or number")
            if (action, contact) == ("dial", "peer"):
                return f"sip:peer@{LOCAL}"
            if (action, contact) == ("transfer", "desk"):
                return DESK
            raise AccessRefusedError("Only the local fixtures are allowed")

        @asynccontextmanager
        async def agent(owner, call_id, goal, sip):
            async def talk(session):
                answered.set()
                await asyncio.Event().wait()  # Ends on transfer or hangup.

            yield talk

        async def report(owner, info):
            result.set_result(info)

        line = await stack.enter_async_context(
            RoomKitTelephonyBackend(
                room_id="private",
                create_line=create_line,
                authorize=authorize,
                create_voice_agent=agent,
                on_result=report,
                transfers=True,
            )
        )
        start = await TelephonyCallTool(line).call(
            {"contact": "peer", "goal": "Navigate the menu"}, scope=scope("start")
        )
        args = {"call_id": start["data"]["call_id"]}
        status = TelephonyGetCallStatusTool(line)
        remote = await incoming
        receiver = CallSession(LOCAL, peer_rtp, remote.sdp_offer)
        await receiver.start()
        stack.push_async_callback(receiver.close)
        keys = []
        receiver.on_dtmf = lambda key, duration: keys.append(key)
        remote.accept(receiver.sdp_answer)
        await answered.wait()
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
        observed = await status.call(args, scope=scope("pending"))
        assert observed["data"]["status"] == "transferring" and not ended.is_set()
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
        expected = "transfer_failed" if busy else "transferred"
        while True:
            observed = await status.call(args, scope=scope("read"))
            if observed["data"]["status"] != "transferring":
                break
            await asyncio.sleep(0.01)
        assert observed["data"]["status"] == expected
        if busy:
            assert not ended.is_set()
            receipt = await TelephonyHangupTool(line).call(args, scope=scope("end"))
            assert receipt["data"]["status"] == "ending"
        else:
            forwarded.hangup(peer_client)
        outcome = await result
        assert outcome["status"] == ("cancelled" if busy else "transferred")
        await ended.wait()
        assert keys == list("00*#")
        print(f"Local DTMF received in order · REFER → {expected} · BYE received")


async def main() -> None:
    await check(busy=False)
    await check(busy=True)


if __name__ == "__main__":
    asyncio.run(main())
