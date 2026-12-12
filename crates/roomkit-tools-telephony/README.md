# roomkit-tools-telephony

Five independently selectable tools over a host-supplied `TelephonyBackend`.
Use `telephony_call` to delegate a question, `telephony_get_call_status` to
read the answer and `telephony_hangup` to end an owned call. Optionally expose
`telephony_send_dtmf` for telephone menus and `telephony_blind_transfer` for
direct transfers. The host owns the directory, authorizations, voice agent,
line and call registry. No SIP library or model is required by the crate.

## Example

```rust
use std::sync::Arc;
use roomkit_tools_core::ToolError;
use roomkit_tools_telephony::{
    TelephonyBackend, TelephonyScope, TelephonySendDtmfInput, TelephonySendDtmfTool,
};
use tokio_util::sync::CancellationToken;

async fn select_menu(
    backend: Arc<dyn TelephonyBackend>,
    scope: &TelephonyScope,
    call_id: String,
    cancel: &CancellationToken,
) -> Result<usize, ToolError> {
    let tool = TelephonySendDtmfTool::new(backend);
    let input = TelephonySendDtmfInput { call_id, digits: "00*#".into() };
    let receipt = tool.call(scope, input, cancel).await?;
    Ok(receipt.data.sent_count)
}
```

Each operation requires trusted room, caller and request identifiers. The
backend must verify ownership, deduplicate requests and check the line state
before acting. A partial submission or an uncertain result must never trigger
an automatic retry. See the [telephony guide](https://github.com/roomkit-live/roomkit-tools/blob/main/guide/telephony.md)
for both languages and local SIP examples.

## License

MIT. Part of [roomkit-tools](https://github.com/roomkit-live/roomkit-tools).
