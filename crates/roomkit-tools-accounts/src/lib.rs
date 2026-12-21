//! Host-scoped account sessions. Discovery never contacts a provider.
#![forbid(unsafe_code)]
mod graph;
mod mail;
#[doc(hidden)]
pub use graph::GraphCall;
pub use graph::{GraphBackend, GraphFuture, MicrosoftGraph};
pub use mail::AppleMail;

use roomkit_tools_core::{Output, ToolError};
use serde_json::Value;

fn invalid(reason: &str) -> ToolError {
    ToolError::InvalidInput(reason.into())
}

fn malformed() -> ToolError {
    ToolError::UnsupportedResource("Unexpected response from the account provider.".into())
}

fn output(data: Value) -> Result<Output<Value>, ToolError> {
    let text = data.to_string();
    if text.chars().count() > 64_000 {
        return Err(ToolError::LimitExceeded(
            "Account result too large. Narrow the request.".into(),
        ));
    }
    Ok(Output::new(data, text))
}
