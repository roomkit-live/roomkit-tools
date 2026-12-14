//! Shared contract and cancellation for geocoding and routing.
use crate::RouteResult;
use roomkit_tools_core::ToolError;
use std::{fmt, future::Future, pin::Pin, time::Duration};
use tokio_util::sync::CancellationToken;

/// One point-to-point lookup.
pub type RouteFuture<'a> =
    Pin<Box<dyn Future<Output = Result<RouteResult, ToolError>> + Send + 'a>>;

/// Host-selected service. Keep credentials and addresses out of debug output.
pub trait RouteBackend: fmt::Debug + Send + Sync {
    /// Stable service identifier.
    fn name(&self) -> &str;
    /// Resolve both places and return an estimate in metres and seconds.
    fn route<'a>(
        &'a self,
        origin: &'a str,
        destination: &'a str,
        mode: &'a str,
        cancel: &'a CancellationToken,
    ) -> RouteFuture<'a>;
}

pub(crate) async fn bounded<T>(
    work: impl Future<Output = Result<T, ToolError>>,
    cancel: &CancellationToken,
) -> Result<T, ToolError> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(ToolError::Cancelled),
        result = tokio::time::timeout(Duration::from_secs(12), work) =>
            result.map_err(|_| ToolError::LimitExceeded("route deadline exceeded".into()))?,
    }
}
