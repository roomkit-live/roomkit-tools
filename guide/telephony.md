# Telephony

Give an agent permission to ask a question by phone, navigate a menu or hand
the call to a person. Select each tool separately. The Rust crate
[`roomkit-tools-telephony`](../crates/roomkit-tools-telephony) defines the
schemas and checks arguments and receipts in both languages. Your
`TelephonyBackend` supplies the directory, permissions, call registry and
transport. Installing the tools opens no line and requires no SIP dependency.

| Tool | Model arguments | Backend action |
| --- | --- | --- |
| `telephony_call` | `goal` and one destination | `dial` starts a voice agent and returns a `call_id` and status |
| `telephony_get_call_status` | `call_id` | `get_call_status` reads the latest state and any final answer |
| `telephony_hangup` | `call_id` | `hangup` cancels dialing or ends an active call, preserving a final result |
| `telephony_send_dtmf` | `call_id`, `digits` | `send_dtmf` submits keys in order and returns `call_id` and `sent_count` |
| `telephony_blind_transfer` | `call_id` and one destination | `blind_transfer` transfers the peer directly, without a consultation call |

A destination is either a directory `contact` such as `"Marie"` or `"front desk"`,
or an international `phone_number` with a leading `+` and 2–15 ASCII digits,
the first nonzero. Resolve internal extensions through the directory. Reject
ambiguous entries. Only the host can select the trunk, SIP URI, credentials,
caller ID, voice profile or reporting destination.

## Select tools

In Python, pass a backend instance to each standalone tool. RoomKit adapters
take a built tool. For example, an assistant allowed to call contacts can
expose the first three tools and optionally enable the other two.

```python
from roomkit_tools import (
    TelephonyBackend, TelephonyCall, TelephonyCallTool,
    TelephonyGetCallStatus, TelephonyGetCallStatusTool,
    TelephonyHangup, TelephonyHangupTool,
    TelephonySendDtmf, TelephonySendDtmfTool,
    TelephonyBlindTransfer, TelephonyBlindTransferTool,
)

def phone_tools(backend: TelephonyBackend, *, menus=False, transfers=False):
    tools = [
        TelephonyCall(TelephonyCallTool(backend)),
        TelephonyGetCallStatus(TelephonyGetCallStatusTool(backend)),
        TelephonyHangup(TelephonyHangupTool(backend)),
    ]
    if menus:
        tools.append(TelephonySendDtmf(TelephonySendDtmfTool(backend)))
    if transfers:
        tools.append(TelephonyBlindTransfer(TelephonyBlindTransferTool(backend)))
    return tools
```

Pass this list to the AI channel. The adapters read the room, acting channel
and tool invocation ID from RoomKit. Standalone callers supply a trusted
`TelephonyScope` separately. Each distinct operation needs a new request ID.

```python
from roomkit_tools import TelephonyCallTool, TelephonyScope

async def ask(backend, request_id):
    scope = TelephonyScope("chat", "assistant", request_id)
    output = await TelephonyCallTool(backend).call(
        {"contact": "Marie", "goal": "Ask when she is free on Friday."},
        scope=scope,
    )
    return output["data"]  # e.g. {"call_id": "c1", "status": "accepted", "reply": None}
```

In Rust, share an `Arc<dyn TelephonyBackend>` and use the corresponding
`Telephony*Tool::new(backend)` and typed input. See the
[standalone DTMF example](../crates/roomkit-tools-telephony/README.md).
Enable the `telephony` feature of `roomkit-tools-roomkit` for adapters such as
`TelephonyCall::new(TelephonyCallTool::new(backend))`.

## Use RoomKit SIP in Python

Import `RoomKitTelephonyBackend` from `roomkit_tools.roomkit_telephony`.
Pass it to the same five tools. The host provides four callbacks.
See the [running example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/telephony/tools/telephony_controls.py).

```python
from roomkit_tools.roomkit_telephony import RoomKitTelephonyBackend

async with RoomKitTelephonyBackend(
    room_id=room_id,
    authorize=authorize,
    create_line=create_line,
    create_voice_agent=create_voice_agent,
    on_result=on_result,
    transfers=True,
) as backend:
    call = TelephonyCallTool(backend)
    # Keep the backend open for the entire originating conversation.
```

- `await authorize(scope, action, contact, phone_number, goal)` returns the approved
  SIP URI or raises `AccessRefusedError`. Actions are `dial` and `transfer`.
- `await create_line()` returns a fresh `SIPVoiceBackend` and a dictionary of
  `dial` options such as `proxy_addr`, `from_uri` and `auth`. The backend
  rejects incoming invitations and closes the line after each call.
- `create_voice_agent(scope, call_id, goal, line)` is an async context manager.
  Prepare the providers on entry, before the INVITE. Yield an async function
  accepting the answered `VoiceSession` and returning a short reply or `None`.
  Release providers on exit. Give the agent its own room and scoped controls.
- `await on_result(scope, info)` delivers the final call state to the owner.
  A failed delivery leaves the state readable in the original session.

The backend permits one concurrent call and retains up to 64 calls and 1024
operation identifiers per session. Defaults are 30 seconds to answer and
300 seconds of conversation. Closing the backend cancels work and clears its
registry. Transfers are opt-in and require a RoomKit SIP backend with
`blind_transfer`. RoomKit 0.123 includes this method.

## Implement the backend

- Authorize every operation against the trusted room and caller. Treat
  `call_id` as a lookup key. Check ownership and the active dialog atomically
  with each control. Grant access to the phone agent separately if it acts
  in its own room. Bind authorization to the resolved target and goal.
  Apply destination policy again on transfer.
- Deduplicate side effects within the owner scope by `request_id`. Reject
  reuse for a different operation. Bound call duration, concurrency, ringing
  and result retention. The host owns cleanup if a Rust future is dropped or
  a Python waiter is cancelled. A request to hang up is explicit.
- Use single-line text. Identifiers and contact names allow up to 256 UTF-8
  bytes, a goal 2048 and an optional final reply 4096. Keep the recipient's
  words separate from instructions. Exclude credentials and keys from logs
  and errors. Raw model arguments can appear in traces, so never use this
  tool for a PIN or other secrets.
- Return a typed receipt in Rust or a dictionary in Python. A wrong call ID,
  impossible count or inconsistent status fails receipt verification. After
  an uncertain submission, reconcile with the transport before acting again.
  Never automatically repeat a dial, key sequence or transfer.

### States and replies

`accepted` acknowledges the request. The line may then be `dialing`,
`ringing` or `answered`. Only `completed` can carry a final `reply`. Other
outcomes include `busy`, `no_answer`, `no_reply`, `rejected`, `cancelled` and
`failed`. Use `ending` during shutdown and `unknown` when the outcome is
uncertain. Deliver a final report to the original conversation with
[reported events](event-sources.md) or look it up by `call_id`.

### Telephone menus and blind transfers

Send 1–32 keys as a string containing `0`–`9`, `*`, `#` or uppercase `A`–`D`.
The backend paces them on an answered call. The receipt counts the submitted
prefix. Only the remote system can confirm what it received or acted on.

For a blind transfer, keep the original leg while the request is
`transferring`. A SIP REFER acceptance alone leaves it pending. In the local
example a final NOTIFY reports the destination's response. Mark the handoff
`transferred` on success. On `transfer_failed`, check whether the original
leg is still available before resuming or hanging up. Use `unknown` if a
final result cannot be established. Attended transfer is outside this API.

## Try it locally

The [two SIP examples](../examples/README.md#telephony-on-loopback) use
loopback sockets and a locally built package. One exercises a delegated
RoomKit call and report delivery. The other runs the shared Python backend
against two SIP peers, verifies receipt of `00*#` including the repeated key
and checks successful and busy transfers. The [French guide](outbound-calls.fr.md)
also covers the Assistant setup and its local integration tests.
