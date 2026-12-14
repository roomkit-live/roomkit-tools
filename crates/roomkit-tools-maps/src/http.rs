//! Never expose request URLs, addresses or API keys in diagnostics.
use crate::malformed;
use reqwest::Url;
use roomkit_tools_core::ToolError;
use roomkit_tools_http::{NetworkPolicy, checked_client, read_body};
use serde_json::Value;
use tokio::{
    sync::Mutex,
    time::{Duration, Instant, sleep_until},
};

pub(crate) type Throttle = Mutex<Option<Instant>>;

pub(crate) async fn get(
    endpoint: &str,
    params: &[(&str, &str)],
    throttle: Option<&Throttle>,
) -> Result<Value, ToolError> {
    let mut url = Url::parse(endpoint).map_err(|_| malformed())?;
    let client = checked_client(&url, &NetworkPolicy::default()).await?;
    url.query_pairs_mut().extend_pairs(params);
    if let Some(gate) = throttle {
        let mut next = gate.lock().await;
        if let Some(time) = *next {
            sleep_until(time).await;
        }
        *next = Some(Instant::now() + Duration::from_secs(1));
    }
    let mut response = client
        .get(url)
        .header(
            reqwest::header::USER_AGENT,
            concat!(
                "roomkit-tools/",
                env!("CARGO_PKG_VERSION"),
                " (+https://github.com/roomkit-live/roomkit-tools)"
            ),
        )
        .send()
        .await
        .map_err(|_| unavailable())?;
    match response.status().as_u16() {
        200 => (),
        400 | 404 => return Err(crate::no_route()),
        401 | 403 => {
            return Err(ToolError::AccessRefused(
                "Routing provider denied access. Check settings.".into(),
            ));
        }
        429 => {
            return Err(ToolError::LimitExceeded(
                "Routing provider rate limit".into(),
            ));
        }
        _ => return Err(unavailable()),
    }
    let bytes = read_body(&mut response, 128 * 1024)
        .await
        .map_err(|_| unavailable())?;
    serde_json::from_slice(&bytes).map_err(|_| malformed())
}

fn unavailable() -> ToolError {
    ToolError::UnsupportedResource("Routing service unavailable".into())
}
