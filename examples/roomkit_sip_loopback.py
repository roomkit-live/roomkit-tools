"""Ask a contact for availability through a pair of local RoomKit SIP endpoints.

Run with roomkit-tools, roomkit[sip] 0.123 or later and numpy. The chat model,
voice model and transcription are scripted. SIP, RTP and report delivery are
real. No external number, trunk, audio device or API key is used.
"""

from __future__ import annotations

import asyncio
import json
import secrets
import socket
from collections.abc import AsyncIterator
from contextlib import AsyncExitStack, ExitStack
from contextvars import Context
from typing import Any
from uuid import uuid4

from aiosipua import SipDigestAuth
from roomkit import (
    AIChannel,
    ChannelCategory,
    HookExecution,
    HookResult,
    HookTrigger,
    InboundMessage,
    RealtimeVoiceChannel,
    RoomKit,
    TextContent,
    WebSocketChannel,
)
from roomkit.models import EventType
from roomkit.providers.ai import AIResponse, AIToolCall, MockAIProvider
from roomkit.sources import SourceDelivery
from roomkit.voice.backends import SIPVoiceBackend
from roomkit.voice.realtime import SIPRealtimeTransport
from roomkit.voice.realtime.mock import MockRealtimeProvider
from roomkit_tools import (
    AccessRefusedError,
    TelephonyCall,
    TelephonyCallTool,
    TelephonyScope,
    reported_events,
    roomkit_owner,
)

LOCAL = "127.0.0.1"
GOAL = "Demande à Marie ses disponibilités pour vendredi."
REPLY = "Vendredi à 15 h."


def endpoints(password: str) -> tuple[SIPVoiceBackend, SIPVoiceBackend, int]:
    """Choose distinct free loopback ports for each endpoint's SIP and RTP sockets."""
    with ExitStack() as stack:

        def port(*, even: bool = False) -> int:
            while True:
                sock = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
                sock.bind((LOCAL, 0))
                number = sock.getsockname()[1]
                if not even or number % 2 == 0:
                    return number

        def endpoint(sip: int, users: dict[str, str] | None = None) -> SIPVoiceBackend:
            rtp = port(even=True)
            return SIPVoiceBackend(
                local_sip_addr=(LOCAL, sip),
                local_rtp_ip=LOCAL,
                rtp_port_start=rtp,
                rtp_port_end=rtp + 2,
                auth_users=users,
            )

        destination = port()
        return endpoint(port()), endpoint(destination, {"agent": password}), destination


class PhoneAgent(MockRealtimeProvider):
    def __init__(self) -> None:
        super().__init__()
        self.heard_peer = asyncio.Event()

    async def send_audio(self, session: Any, audio: bytes) -> None:
        await super().send_audio(session, audio)
        if any(audio):
            self.heard_peer.set()


async def conversation(
    case: str,
    goal: str,
    call_id: str,
    caller: SIPVoiceBackend,
    peer: SIPVoiceBackend,
    destination: int,
    password: str,
) -> dict[str, str]:
    connected = asyncio.get_running_loop().create_future()
    peer.on_call(connected.set_result)
    heard_agent = asyncio.Event()
    peer.subscribe_audio_received(lambda _, frame: heard_agent.set() if any(frame.data) else None)
    hung_up = asyncio.Event()
    listener = caller if case == "no_reply" else peer
    listener.on_call_disconnected(lambda _: hung_up.set())

    try:
        phone = await caller.dial(
            to_uri=f"sip:marie@{LOCAL}",
            from_uri=f"sip:agent@{LOCAL}",
            proxy_addr=(LOCAL, destination),
            auth=SipDigestAuth(username="agent", password=password),
            channel_id="phone",
            room_id=call_id,
            timeout=0.5 if case == "no_answer" else 3,
        )
    except TimeoutError:
        return {"status": "no_answer"}
    except RuntimeError as error:
        if str(error).startswith("Call rejected: 486 "):
            return {"status": "busy"}
        raise

    remote = await connected
    async with RoomKit() as kit:
        provider = PhoneAgent()
        channel = RealtimeVoiceChannel(
            "phone",
            provider=provider,
            transport=SIPRealtimeTransport(caller),
            system_prompt=f"Présente-toi comme assistant IA de Camille. {goal}",
        )
        kit.register_channel(channel)
        await kit.create_room(room_id=call_id)
        await kit.attach_channel(call_id, "phone")
        reply = asyncio.get_running_loop().create_future()

        @kit.hook(HookTrigger.ON_TRANSCRIPTION)
        async def collect(event: Any, context: Any) -> HookResult:
            assert context.room.id == call_id
            if event.role == "user" and event.is_final and not reply.done():
                reply.set_result(event.text)
            return HookResult.allow()

        agent = await kit.join(call_id, "phone", connection=phone)
        config = next(c.args for c in provider.calls if c.method == "connect")
        assert GOAL in config["system_prompt"] and not config["tools"]
        await channel.inject_text(agent, "Commence l’appel.", role="user", start_audio_stream=True)

        # Send non-silent PCM through the actual codec and bridge in both directions.
        await provider.simulate_response_start(agent)
        await provider.simulate_audio(agent, b"\x00\x10\x00\xf0" * 2400)
        await provider.simulate_response_end(agent)
        await heard_agent.wait()
        if case == "no_reply":
            await peer.disconnect(remote)
            await hung_up.wait()
            assert not reply.done()
            return {"status": "no_reply"}

        await peer.send_audio(remote, b"\x00\x20\x00\xe0" * 800)
        peer.end_of_response(remote)
        await provider.heard_peer.wait()

        await provider.simulate_transcription(agent, "Êtes-vous disponible vendredi ?")
        await provider.simulate_transcription(agent, "Vendredi", role="user", is_final=False)
        await provider.simulate_transcription(agent, REPLY, role="user")
        answer = await reply
        await caller.disconnect(phone)
        await hung_up.wait()
        return {"status": "completed", "reply": answer}


async def local_call(case: str, goal: str, call_id: str) -> dict[str, str]:
    password = secrets.token_hex(16)
    caller, peer, destination = endpoints(password)
    caller.set_invite_filter(lambda _: (403, "Forbidden"))
    invited = asyncio.Event()

    async def receive(_invite: Any) -> tuple[int, str] | None:
        invited.set()  # Only reached after the digest challenge.
        if case == "busy":
            return 486, "Busy Here"
        if case == "no_answer":
            await asyncio.Event().wait()  # Cancelled when the fixture shuts down.
        return None

    peer.set_invite_filter(receive)
    async with AsyncExitStack() as stack:
        for backend in (peer, caller):
            stack.push_async_callback(backend.close)
            await backend.start()
        result = await conversation(case, goal, call_id, caller, peer, destination, password)
        assert invited.is_set()
        return result


class Call:
    """One host-authorized request. The event source can never initiate a dial."""

    def __init__(self, tasks: asyncio.TaskGroup, case: str, owner: str) -> None:
        self.tasks = tasks
        self.case = case
        self.owner = owner
        self.id = uuid4().hex
        self.started = False
        self.results: asyncio.Queue[dict[str, str] | None] = asyncio.Queue()

    async def dial(
        self, scope: TelephonyScope, *, contact: str | None, phone_number: str | None, goal: str
    ) -> dict[str, str]:
        if (
            roomkit_owner(scope.room_id, scope.caller_id) != self.owner
            or self.started
            or (contact, phone_number, goal) != ("Marie", None, GOAL)
        ):
            raise AccessRefusedError("Only the approved local call is available.")
        self.started = True
        self.tasks.create_task(self.run(goal), context=Context())
        return {"call_id": self.id, "status": "accepted"}

    async def run(self, goal: str) -> None:
        outcome = await local_call(self.case, goal, self.id)
        self.results.put_nowait({"kind": "call_ended", "call_id": self.id, **outcome})

    async def __aiter__(self) -> AsyncIterator[dict[str, str]]:
        while (report := await self.results.get()) is not None:
            yield report

    def close(self) -> None:
        self.results.put_nowait(None)


async def check(case: str, summary: str) -> None:
    request = AIToolCall(
        id="request", name="telephony_call", arguments={"contact": "Marie", "goal": GOAL}
    )
    model = MockAIProvider(
        ai_responses=[
            AIResponse(content="", finish_reason="tool_calls", tool_calls=[request]),
            AIResponse(content="Demande acceptée."),
            AIResponse(content=summary),
        ]
    )
    async with asyncio.timeout(12), RoomKit() as kit, asyncio.TaskGroup() as tasks:
        call = Call(tasks, case, roomkit_owner("chat", "ai"))
        kit.register_channel(
            AIChannel("ai", provider=model, tools=[TelephonyCall(TelephonyCallTool(call))])
        )
        kit.register_channel(WebSocketChannel("user"))
        await kit.create_room(room_id="chat")
        await kit.attach_channel("chat", "user")
        await kit.attach_channel("chat", "ai", category=ChannelCategory.INTELLIGENCE)
        delivered = asyncio.get_running_loop().create_future()

        @kit.hook(HookTrigger.AFTER_BROADCAST, HookExecution.ASYNC)
        async def on_message(event: Any, _context: Any) -> None:
            # Match the committed follow-up to the call, even after the user turn ended.
            if (
                event.room_id != "chat"
                or event.source.channel_id != "ai"
                or event.type != EventType.MESSAGE
                or not event.responds_to
            ):
                return
            parent = await kit.store.get_event(event.responds_to)
            if (
                parent
                and parent.room_id == event.room_id
                and parent.type == EventType.REPORT
                and parent.metadata.get("report", {}).get("source") == "calls"
                and parent.metadata.get("observation", {}).get("call_id") == call.id
            ):
                delivered.set_result(event.content.body)

        await kit.attach_source(
            "calls",
            reported_events("calls", lambda: call),
            delivery=SourceDelivery(room_id="chat", addressed_to=["ai"], strategy="wait_for_idle"),
        )
        try:
            await kit.process_inbound(
                InboundMessage(
                    channel_id="user",
                    sender_id="camille",
                    content=TextContent(
                        body="Appelle Marie et demande-lui ses disponibilités pour vendredi."
                    ),
                ),
                room_id="chat",
            )
            receipt = model.calls[1].messages[-1]
            assert receipt.role == "tool"
            assert json.loads(receipt.content[0].result) == {
                "status": "accepted",
                "call_id": call.id,
                "reply": None,
            }
            followup = await delivered
            assert followup == summary
            reports = [e for e in await kit.store.list_events("chat") if e.type == EventType.REPORT]
            expected = {"kind": "call_ended", "call_id": call.id, "status": case}
            if case == "completed":
                expected["reply"] = REPLY
            assert [e.metadata["observation"] for e in reports] == [expected]
            assert json.dumps(expected) in model.calls[2].messages[-1].content
            print(f"{case} → {followup}")
        finally:
            await kit.detach_source("calls")


async def main() -> None:
    print("Simulation locale · modèles et transcriptions simulés · SIP et RTP sur 127.0.0.1")
    await check("completed", f"Marie a répondu « {REPLY} »")
    await check("busy", "La ligne de Marie est occupée.")
    await check("no_answer", "Marie n’a pas décroché.")
    await check("no_reply", "La communication a pris fin avant que Marie réponde à la question.")


if __name__ == "__main__":
    asyncio.run(main())
