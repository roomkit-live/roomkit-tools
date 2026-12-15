//! One regular-session price for a single exchange-qualified listing.
use crate::{WatchBackend, WatchFuture};
use jiff::Timestamp;
use reqwest::{
    Url,
    header::{AUTHORIZATION, HeaderValue},
};
use roomkit_tools_core::ToolError;
use roomkit_tools_http::{NetworkPolicy, checked_client, read_body};
use serde::Deserialize;
use std::{fmt, time::Duration};
use tokio_util::sync::CancellationToken;

pub(crate) const NAME: &str = "stock:twelve-data";
const MAX_AGE_SECONDS: i64 = 20 * 60;

/// A Twelve Data regular-session equity price. No extended-hours or stale closes.
pub struct TwelveDataWatch {
    authorization: HeaderValue,
}

impl fmt::Debug for TwelveDataWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TwelveDataWatch").finish_non_exhaustive()
    }
}

fn invalid_key() -> ToolError {
    ToolError::InvalidInput("Twelve Data requires an API key".into())
}

fn unavailable() -> ToolError {
    ToolError::UnsupportedResource("Stock quote unavailable or listing mismatch".into())
}

pub(crate) fn listing<'a>(
    resource: &'a str,
    measure: &str,
    currency: &str,
) -> Result<(&'a str, &'a str), ToolError> {
    let (symbol, exchange) = resource.split_once(':').unwrap_or_default();
    let valid = |text: &str| {
        (1..=24).contains(&text.len())
            && text.starts_with(|c: char| c.is_ascii_alphanumeric())
            && text
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-'))
    };
    if !valid(symbol)
        || !valid(exchange)
        || measure != "price"
        || currency.len() != 3
        || !currency.bytes().all(|c| c.is_ascii_uppercase())
    {
        return Err(ToolError::InvalidInput(
            "Use SYMBOL:EXCHANGE, measure price and a three-letter currency".into(),
        ));
    }
    Ok((symbol, exchange))
}

#[derive(Deserialize)]
struct Quote {
    symbol: String,
    exchange: String,
    currency: String,
    close: String,
    is_market_open: bool,
    #[serde(default)]
    is_extended_hours: bool,
    last_quote_at: Option<i64>,
}

impl Quote {
    fn price(
        self,
        symbol: &str,
        exchange: &str,
        currency: &str,
        now: i64,
    ) -> Result<Option<f64>, ToolError> {
        if self.symbol != symbol || self.exchange != exchange || self.currency != currency {
            return Err(unavailable());
        }
        if !self.is_market_open
            || self.is_extended_hours
            || !self
                .last_quote_at
                .is_some_and(|at| (now - MAX_AGE_SECONDS..=now).contains(&at))
        {
            return Ok(None);
        }
        let price = self.close.parse::<f64>().map_err(|_| unavailable())?;
        if !price.is_finite() || price <= 0.0 {
            return Err(unavailable());
        }
        Ok(Some(price))
    }
}

fn check_status(code: u16) -> Result<(), ToolError> {
    match code {
        200 => Ok(()),
        401 | 403 => Err(ToolError::AccessRefused(
            "Check the Twelve Data key and exchange access".into(),
        )),
        429 => Err(ToolError::LimitExceeded("Twelve Data rate limit".into())),
        _ => Err(unavailable()),
    }
}

impl TwelveDataWatch {
    /// Bind the host credential without making a request.
    /// # Errors
    /// An empty or malformed key is rejected.
    pub fn new(api_key: &str) -> Result<Self, ToolError> {
        if api_key.is_empty() || !api_key.bytes().all(|c| c.is_ascii_graphic()) {
            return Err(invalid_key());
        }
        let mut authorization =
            HeaderValue::from_str(&format!("apikey {api_key}")).map_err(|_| invalid_key())?;
        authorization.set_sensitive(true);
        Ok(Self { authorization })
    }

    async fn quote(
        &self,
        symbol: &str,
        exchange: &str,
        currency: &str,
    ) -> Result<Option<f64>, ToolError> {
        let mut url = Url::parse("https://api.twelvedata.com/quote").map_err(|_| unavailable())?;
        let client = checked_client(&url, &NetworkPolicy::default()).await?;
        url.query_pairs_mut()
            .extend_pairs([("symbol", symbol), ("exchange", exchange)]);
        let mut response = client
            .get(url)
            .header(AUTHORIZATION, self.authorization.clone())
            .send()
            .await
            .map_err(|_| unavailable())?;
        check_status(response.status().as_u16())?;
        let bytes = read_body(&mut response, 64 * 1024)
            .await
            .map_err(|_| unavailable())?;
        // The provider can return a JSON error inside HTTP 200.
        let data: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        if let Some(code) = data.get("code") {
            check_status(serde_json::from_value(code.clone()).map_err(|_| unavailable())?)?;
        }
        let quote: Quote = serde_json::from_value(data).map_err(|_| unavailable())?;
        quote.price(symbol, exchange, currency, Timestamp::now().as_second())
    }
}

impl WatchBackend for TwelveDataWatch {
    fn name(&self) -> &'static str {
        NAME
    }

    fn read<'a>(
        &'a self,
        resource: &'a str,
        measure: &'a str,
        reading_unit: &'a str,
        cancel: &'a CancellationToken,
    ) -> WatchFuture<'a> {
        Box::pin(async move {
            let (symbol, exchange) = listing(resource, measure, reading_unit)?;
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(ToolError::Cancelled),
                result = tokio::time::timeout(Duration::from_secs(10), self.quote(symbol, exchange, reading_unit)) =>
                    result.map_err(|_| unavailable())?,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn current() -> Quote {
        Quote {
            symbol: "ABC".into(),
            exchange: "NASDAQ".into(),
            currency: "USD".into(),
            close: "25.50".into(),
            is_market_open: true,
            is_extended_hours: false,
            last_quote_at: Some(1_000),
        }
    }

    #[test]
    fn only_recent_regular_session_quotes() -> Result<(), ToolError> {
        let read = |q: Quote| q.price("ABC", "NASDAQ", "USD", 2_200);
        assert_eq!(read(current())?, Some(25.5));
        for at in [None, Some(999), Some(2_201)] {
            assert_eq!(
                read(Quote {
                    last_quote_at: at,
                    ..current()
                })?,
                None
            );
        }
        assert_eq!(
            read(Quote {
                is_market_open: false,
                ..current()
            })?,
            None
        );
        assert_eq!(
            read(Quote {
                is_extended_hours: true,
                ..current()
            })?,
            None
        );
        for price in ["0", "NaN", "inf", "-1", ""] {
            assert!(
                read(Quote {
                    close: price.into(),
                    ..current()
                })
                .is_err()
            );
        }
        for (symbol, exchange, currency) in [
            ("AB", "NASDAQ", "USD"),
            ("ABC", "TSX", "USD"),
            ("ABC", "NASDAQ", "CAD"),
        ] {
            assert!(current().price(symbol, exchange, currency, 1_000).is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn single_listing_and_secret_boundary() -> Result<(), ToolError> {
        for resource in [
            "AAPL",
            "AAPL:",
            "AAPL:NASDAQ,MSFT",
            "AAPL:NASDAQ?x",
            ":NASDAQ",
        ] {
            assert!(listing(resource, "price", "USD").is_err());
        }
        assert!(listing("ABC:TSX", "price", "$").is_err());
        assert!(listing("ABC:TSX", "volume", "CAD").is_err());
        assert!(TwelveDataWatch::new("key\nvalue").is_err());
        let provider = TwelveDataWatch::new("test-key")?;
        assert!(!format!("{provider:?}").contains("test-key"));
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            provider.read("ABC:TSX", "price", "CAD", &cancel).await,
            Err(ToolError::Cancelled)
        ));
        assert!(matches!(
            check_status(403),
            Err(ToolError::AccessRefused(_))
        ));
        assert!(matches!(
            check_status(429),
            Err(ToolError::LimitExceeded(_))
        ));
        Ok(())
    }
}
