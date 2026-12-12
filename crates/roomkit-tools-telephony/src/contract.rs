use std::fmt;

use roomkit_tools_core::{Output, ToolError};
use schemars::{JsonSchema, Schema};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Trusted context supplied separately from the model's arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelephonyScope {
    /// Conversation owning this call.
    pub room_id: String,
    /// Acting agent in that conversation.
    pub caller_id: String,
    /// Host operation identifier for deduplication. Distinct from the phone call ID.
    pub request_id: String,
}

impl TelephonyScope {
    #[doc(hidden)]
    pub fn validate(&self) -> Result<(), ToolError> {
        bounded(&self.room_id, "room_id", 256)?;
        bounded(&self.caller_id, "caller_id", 256)?;
        bounded(&self.request_id, "request_id", 256)
    }
}

/// A mission for one recipient. Choose exactly one destination.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = exactly_one_destination)]
pub struct TelephonyCallInput {
    /// Host directory contact. Omit when providing a phone number.
    pub contact: Option<String>,
    /// International number with a leading + and 2 to 15 digits.
    pub phone_number: Option<String>,
    /// The question or mission for the phone agent, up to 2048 UTF-8 bytes.
    pub goal: String,
}

/// Read a single call.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TelephonyGetCallStatusInput {
    /// Identifier from `telephony_call`.
    pub call_id: String,
}

/// End one call or cancel its pending dial.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TelephonyHangupInput {
    /// Identifier from `telephony_call`.
    pub call_id: String,
}

/// Keys for a telephone menu. The backend controls tone duration and spacing.
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TelephonySendDtmfInput {
    /// Answered call to control.
    pub call_id: String,
    /// Keys in transmission order. Preserve leading zeroes.
    #[schemars(length(min = 1, max = 32), regex(pattern = r"^[0-9A-D*#]+$"))]
    pub digits: String,
}

impl fmt::Debug for TelephonySendDtmfInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TelephonySendDtmfInput")
            .field("call_id", &self.call_id)
            .field("digits", &"[redacted]")
            .finish()
    }
}

/// Blind transfer of one live call to a host-approved destination.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = exactly_one_destination)]
pub struct TelephonyBlindTransferInput {
    /// Answered call to transfer.
    pub call_id: String,
    /// Host directory contact, including a named internal extension.
    pub contact: Option<String>,
    /// International number with a leading + and 2 to 15 digits.
    pub phone_number: Option<String>,
}

fn exactly_one_destination(schema: &mut Schema) {
    schema.insert("anyOf".into(), serde_json::json!([
        {"required":["contact"],"properties":{"contact":{"type":"string"},"phone_number":{"type":"null"}}},
        {"required":["phone_number"],"properties":{"phone_number":{"type":"string","pattern":r"^\+[1-9][0-9]{1,14}$"},"contact":{"type":"null"}}}
    ]));
}

/// Observed line state. Only a completed call can carry a final answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CallState {
    /// Admitted by the host.
    Accepted,
    /// Dial in progress.
    Dialing,
    /// Remote ringing confirmed.
    Ringing,
    /// Connected.
    Answered,
    /// Blind transfer pending final confirmation.
    Transferring,
    /// Transfer failed. Check the line before further controls.
    TransferFailed,
    /// Transfer confirmed. The original agent has relinquished the line.
    Transferred,
    /// Shutdown requested.
    Ending,
    /// Ended normally.
    Completed,
    /// Destination busy.
    Busy,
    /// No pickup.
    NoAnswer,
    /// Answered without an actionable reply.
    NoReply,
    /// Destination rejected the call.
    Rejected,
    /// Cancelled by the host.
    Cancelled,
    /// Ended with a failure.
    Failed,
    /// Indeterminate. Check status and avoid automatic retries.
    Unknown,
}

/// A safe snapshot of an owned call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CallInfo {
    /// Opaque host-issued identifier.
    pub call_id: String,
    /// Last observed state.
    pub status: CallState,
    /// Short final answer from the recipient, up to 4096 UTF-8 bytes.
    pub reply: Option<String>,
}

/// How many keys the local transport submitted, without exposing their values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DtmfReceipt {
    /// Call that received this operation.
    pub call_id: String,
    /// Length of the submitted prefix. The remote menu may not have acted on it.
    pub sent_count: usize,
}

fn bounded(value: &str, name: &str, limit: usize) -> Result<(), ToolError> {
    if value.len() > limit {
        return Err(ToolError::LimitExceeded(format!(
            "{name} exceeds {limit} UTF-8 bytes"
        )));
    }
    if value.trim().is_empty() || value.chars().any(char::is_control) {
        return Err(ToolError::InvalidInput(format!(
            "{name} must be nonblank single-line text"
        )));
    }
    Ok(())
}

fn destination(contact: Option<&str>, number: Option<&str>) -> Result<(), ToolError> {
    match (contact, number) {
        (Some(name), None) => {
            bounded(name, "contact", 256)?;
            if name.contains([':', '@', '<', '>']) {
                return Err(ToolError::InvalidInput(
                    "use a directory contact, not a URI".into(),
                ));
            }
            Ok(())
        }
        (None, Some(phone)) => {
            if let Some(digits) = phone.strip_prefix('+')
                && (2..=15).contains(&digits.len())
                && !digits.starts_with('0')
                && digits.bytes().all(|c| c.is_ascii_digit())
            {
                return Ok(());
            }
            Err(ToolError::InvalidInput(
                "phone_number must be an international +number".into(),
            ))
        }
        _ => Err(ToolError::InvalidInput(
            "provide exactly one of contact or phone_number".into(),
        )),
    }
}

// Never reflect the supplied JSON or an invalid backend receipt in errors.
fn bad_receipt() -> ToolError {
    ToolError::Io {
        operation: "verify telephony receipt. Check call status before any further action",
        source: std::io::Error::other("invalid telephony receipt"),
    }
}

/// Shared contracts for the Python binding.
#[doc(hidden)]
pub trait TelephonyContract: Serialize + DeserializeOwned {
    type Receipt: Serialize + DeserializeOwned;
    fn validate(&self) -> Result<(), ToolError>;
    fn render(&self, receipt: Self::Receipt) -> Result<Output<Self::Receipt>, ToolError>;

    fn render_json(&self, json: &str) -> Result<String, ToolError> {
        if json.len() > 65536 {
            return Err(bad_receipt());
        }
        let receipt = serde_json::from_str(json).map_err(|_| bad_receipt())?;
        serde_json::to_string(&self.render(receipt)?).map_err(|_| bad_receipt())
    }
}

#[doc(hidden)]
pub fn decode<T: TelephonyContract>(json: &str) -> Result<T, ToolError> {
    if json.len() > 65536 {
        return Err(ToolError::LimitExceeded(
            "telephony arguments exceed 64 KiB".into(),
        ));
    }
    let input: T = serde_json::from_str(json)
        .map_err(|_| ToolError::InvalidInput("invalid telephony arguments".into()))?;
    input.validate()?;
    Ok(input)
}

fn receipt(info: CallInfo, expected: Option<&str>) -> Result<Output<CallInfo>, ToolError> {
    if bounded(&info.call_id, "call_id", 256).is_err()
        || expected.is_some_and(|id| info.call_id != id)
        || info.reply.as_ref().is_some_and(|text| {
            info.status != CallState::Completed || bounded(text, "reply", 4096).is_err()
        })
    {
        return Err(bad_receipt());
    }
    let text = serde_json::to_string(&info).map_err(|_| bad_receipt())?;
    Ok(Output::new(info, text))
}

impl TelephonyContract for TelephonyCallInput {
    type Receipt = CallInfo;
    fn validate(&self) -> Result<(), ToolError> {
        destination(self.contact.as_deref(), self.phone_number.as_deref())?;
        bounded(&self.goal, "goal", 2048)
    }
    fn render(&self, info: CallInfo) -> Result<Output<CallInfo>, ToolError> {
        receipt(info, None)
    }
}

impl TelephonyContract for TelephonyGetCallStatusInput {
    type Receipt = CallInfo;
    fn validate(&self) -> Result<(), ToolError> {
        bounded(&self.call_id, "call_id", 256)
    }
    fn render(&self, info: CallInfo) -> Result<Output<CallInfo>, ToolError> {
        receipt(info, Some(&self.call_id))
    }
}

impl TelephonyContract for TelephonyHangupInput {
    type Receipt = CallInfo;
    fn validate(&self) -> Result<(), ToolError> {
        bounded(&self.call_id, "call_id", 256)
    }
    fn render(&self, info: CallInfo) -> Result<Output<CallInfo>, ToolError> {
        if matches!(
            info.status,
            CallState::Accepted
                | CallState::Dialing
                | CallState::Ringing
                | CallState::Answered
                | CallState::Transferring
                | CallState::TransferFailed
        ) {
            return Err(bad_receipt());
        }
        receipt(info, Some(&self.call_id))
    }
}

impl TelephonyContract for TelephonyBlindTransferInput {
    type Receipt = CallInfo;
    fn validate(&self) -> Result<(), ToolError> {
        bounded(&self.call_id, "call_id", 256)?;
        destination(self.contact.as_deref(), self.phone_number.as_deref())
    }
    fn render(&self, info: CallInfo) -> Result<Output<CallInfo>, ToolError> {
        if !matches!(
            info.status,
            CallState::Transferring
                | CallState::Transferred
                | CallState::TransferFailed
                | CallState::Unknown
        ) {
            return Err(bad_receipt());
        }
        receipt(info, Some(&self.call_id))
    }
}

impl TelephonyContract for TelephonySendDtmfInput {
    type Receipt = DtmfReceipt;
    fn validate(&self) -> Result<(), ToolError> {
        bounded(&self.call_id, "call_id", 256)?;
        bounded(&self.digits, "digits", 32)?;
        if !self
            .digits
            .bytes()
            .all(|d| matches!(d,b'0'..=b'9'|b'*'|b'#'|b'A'..=b'D'))
        {
            return Err(ToolError::InvalidInput(
                "expected DTMF keys 0-9, *, # or A-D".into(),
            ));
        }
        Ok(())
    }
    fn render(&self, result: DtmfReceipt) -> Result<Output<DtmfReceipt>, ToolError> {
        if result.call_id != self.call_id || result.sent_count > self.digits.len() {
            return Err(bad_receipt());
        }
        let text = format!(
            "Submitted {} of {} DTMF keys.",
            result.sent_count,
            self.digits.len()
        );
        Ok(Output::new(result, text))
    }
}
