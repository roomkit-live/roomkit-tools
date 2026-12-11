//! Native observation streams attached to a RoomKit conversation.
use std::future::{Future, poll_fn};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use futures_core::Stream;
use roomkit::model::{ChannelId, EventReport, InboundMessage, TextContent, Timestamp};
use roomkit::sources::{EmitCallback, SourceFuture, SourceHealth, SourceProvider, SourceStatus};
use roomkit_tools_core::ToolError;
use serde::Serialize;
use tokio_util::sync::CancellationToken;

type ToMessage<E> =
    Arc<dyn Fn(E) -> SourceFuture<'static, Result<Option<InboundMessage>, String>> + Send + Sync>;

/// Adapt a factory of native event streams to [`RoomKit::attach_source`](roomkit::RoomKit::attach_source).
///
/// Use one provider per attachment. Each start opens a fresh stream. By default its serialized observation is the
/// report's JSON text and `metadata["observation"]`, and its `kind` names the report.
/// Pass a callback to map a typed observation to a reported [`InboundMessage`],
/// or return `Ok(None)` to discard it before delivery. The host chooses the room,
/// recipients, timing and silent delivery when attaching the provider.
/// Detaching drops the in-flight factory, stream or transformation.
pub fn reported_events<E, S, F, Open>(
    name: &str,
    open_events: Open,
    to_message: Option<ToMessage<E>>,
) -> Arc<dyn SourceProvider>
where
    E: Serialize + Send + 'static,
    S: Stream<Item = Result<E, ToolError>> + Send + 'static,
    F: Future<Output = Result<S, ToolError>> + Send,
    Open: Fn() -> F + Send + Sync + 'static,
{
    Arc::new(ReportedEvents {
        name: name.to_owned(),
        open_events,
        to_message,
        state: Mutex::default(),
    })
}

struct ReportedEvents<Open, E> {
    name: String,
    open_events: Open,
    to_message: Option<ToMessage<E>>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    running: Option<CancellationToken>,
    health: SourceHealth,
}

fn state(lock: &Mutex<State>) -> MutexGuard<'_, State> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Also release the run if RoomKit aborts its task while detaching.
struct Run<'a>(&'a Mutex<State>);

impl Drop for Run<'_> {
    fn drop(&mut self) {
        let mut state = state(self.0);
        state.running = None;
        if state.health.status != SourceStatus::Error {
            state.health.status = SourceStatus::Stopped;
        }
    }
}

fn now() -> Option<Timestamp> {
    Timestamp::UNIX_EPOCH.checked_add(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()?,
    )
}

fn default_message<E: Serialize>(name: &str, event: E) -> Result<InboundMessage, String> {
    let observation = serde_json::to_value(event).map_err(|e| e.to_string())?;
    let kind = observation
        .get("kind")
        .and_then(|v| v.as_str())
        .ok_or("an observation needs a string kind")?;
    let mut report = EventReport::new(name);
    kind.clone_into(&mut report.kind);
    let mut message = InboundMessage::new(
        ChannelId::new(name).map_err(|e| e.to_string())?,
        name,
        TextContent::new(roomkit_ai::dumps(&observation)),
    );
    message.report = Some(report);
    message.metadata.insert("observation".into(), observation);
    Ok(message)
}

impl<Open, E, F, S> SourceProvider for ReportedEvents<Open, E>
where
    E: Serialize + Send + 'static,
    S: Stream<Item = Result<E, ToolError>> + Send,
    F: Future<Output = Result<S, ToolError>> + Send,
    Open: Fn() -> F + Send + Sync + 'static,
{
    fn name(&self) -> &str {
        &self.name
    }

    fn start(&self, emit: EmitCallback) -> SourceFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let cancel = CancellationToken::new();
            {
                let mut state = state(&self.state);
                if state.running.is_some() {
                    return Err("This event source already has an active run".into());
                }
                state.running = Some(cancel.clone());
                state.health.status = SourceStatus::Connecting;
                state.health.error = None;
            }
            let _run = Run(&self.state);
            emit.set_status(SourceStatus::Connecting, None);
            let consume = async {
                let stream = (self.open_events)().await.map_err(|e| e.to_string())?;
                let mut stream = std::pin::pin!(stream);
                {
                    let mut state = state(&self.state);
                    if cancel.is_cancelled() {
                        return Ok(());
                    }
                    state.health.status = SourceStatus::Connected;
                    state.health.connected_at = now();
                }
                emit.set_status(SourceStatus::Connected, None);
                while !cancel.is_cancelled() {
                    tokio::task::consume_budget().await;
                    let Some(event) = poll_fn(|cx| stream.as_mut().poll_next(cx)).await else {
                        break;
                    };
                    let event = event.map_err(|e| e.to_string())?;
                    let message = match &self.to_message {
                        Some(convert) => convert(event).await?,
                        None => Some(default_message(self.name(), event)?),
                    };
                    let Some(message) = message else { continue };
                    if message.report.is_none() {
                        return Err(
                            "to_message must return an InboundMessage with a report, or None"
                                .to_owned(),
                        );
                    }
                    if cancel.is_cancelled() {
                        break;
                    }
                    {
                        let mut state = state(&self.state);
                        state.health.messages_received =
                            state.health.messages_received.saturating_add(1);
                        state.health.last_message_at = now();
                    }
                    emit.emit(message).await.map_err(|e| e.to_string())?;
                }
                Ok(())
            };
            let result = tokio::select! {
                biased;
                () = cancel.cancelled() => Ok(()),
                result = consume => result,
            };
            let status = if result.is_ok() {
                SourceStatus::Stopped
            } else {
                SourceStatus::Error
            };
            let error = result.as_ref().err().cloned();
            {
                let mut state = state(&self.state);
                state.health.status = status;
                state.health.error.clone_from(&error);
            }
            emit.set_status(status, error);
            result
        })
    }

    fn stop(&self) -> SourceFuture<'_, Result<(), String>> {
        Box::pin(async {
            let mut state = state(&self.state);
            if let Some(cancel) = &state.running {
                cancel.cancel();
            }
            state.health.status = SourceStatus::Stopped;
            Ok(())
        })
    }

    fn tracks_status(&self) -> bool {
        true
    }

    fn status(&self) -> SourceStatus {
        state(&self.state).health.status
    }

    fn healthcheck(&self) -> SourceFuture<'_, Result<SourceHealth, String>> {
        Box::pin(async { Ok(state(&self.state).health.clone()) })
    }
}
