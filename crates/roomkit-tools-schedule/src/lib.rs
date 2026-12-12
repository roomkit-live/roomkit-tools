//! Time as a pull-driven source of observations. A host chooses what to do
//! when an occurrence is due. This crate runs no jobs and keeps no history.

mod cron;

use std::{
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use futures_core::Stream;
use jiff::Timestamp;
use roomkit_tools_core::ToolError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::time::{Sleep, sleep};

use cron::Cron;

fn invalid(reason: &str) -> ToolError {
    ToolError::InvalidInput(reason.to_owned())
}

fn timestamp(value: &str) -> Result<Timestamp, ToolError> {
    value
        .parse()
        .map_err(|_| invalid("Expected a timestamp with a UTC offset or Z."))
}

#[derive(Clone, Debug)]
enum Rule {
    Once(Timestamp),
    Interval { anchor: Timestamp, period_ns: i128 },
    Cron(Cron),
}

/// A validated, reusable schedule. Previewing it does not advance a stream.
#[derive(Clone, Debug)]
pub struct Schedule(Rule);

impl Schedule {
    /// Choose one of an absolute timestamp, a positive interval in seconds,
    /// or a numeric five-field cron expression. Use timestamps with an
    /// explicit offset. An interval first fires one period after its anchor
    /// (default now). Cron uses an IANA time zone (default UTC).
    ///
    /// # Errors
    /// Rejects malformed or conflicting options, unknown zones and impossible dates.
    pub fn new(
        once: Option<&str>,
        interval_seconds: Option<u64>,
        cron: Option<&str>,
        timezone: Option<&str>,
        anchor: Option<&str>,
    ) -> Result<Self, ToolError> {
        Ok(Self(
            match (once, interval_seconds, cron, timezone, anchor) {
                (Some(at), None, None, None, None) => Rule::Once(timestamp(at)?),
                (None, Some(0), None, None, _) => {
                    return Err(invalid("An interval must be positive."));
                }
                (None, Some(seconds), None, None, origin) => {
                    let anchor = origin
                        .map(timestamp)
                        .transpose()?
                        .unwrap_or_else(Timestamp::now);
                    let period_ns = i128::from(seconds) * 1_000_000_000;
                    if Timestamp::from_nanosecond(anchor.as_nanosecond() + period_ns).is_err() {
                        return Err(invalid("The first interval is out of range."));
                    }
                    Rule::Interval { anchor, period_ns }
                }
                (None, None, Some(expression), zone, None) => {
                    Rule::Cron(Cron::parse(expression, zone.unwrap_or("UTC"))?)
                }
                _ => {
                    return Err(invalid(
                        "Choose once, interval_seconds with optional anchor, or cron with optional timezone.",
                    ));
                }
            },
        ))
    }

    /// Return the next UTC timestamp strictly after the supplied instant,
    /// or None when there are no more occurrences.
    ///
    /// # Errors
    /// Returns an invalid input error for a timestamp without an offset or outside the supported range.
    pub fn next_after(&self, after: &str) -> Result<Option<String>, ToolError> {
        Ok(self.next(timestamp(after)?).map(|at| at.to_string()))
    }

    fn next(&self, after: Timestamp) -> Option<Timestamp> {
        match &self.0 {
            Rule::Once(at) => (*at > after).then_some(*at),
            Rule::Interval { anchor, period_ns } => {
                let start = anchor.as_nanosecond();
                let periods = (after.as_nanosecond() - start).max(0) / period_ns + 1;
                Timestamp::from_nanosecond(start + periods * period_ns).ok()
            }
            Rule::Cron(cron) => cron.next(after),
        }
    }
}

/// What happened on a schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleEventKind {
    /// An occurrence is due.
    ScheduleDue,
}

/// An occurrence, independent of the time the consumer reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ScheduleEvent {
    /// The kind of observation.
    pub kind: ScheduleEventKind,
    /// The intended instant in UTC, suitable for pairing with a rule identifier.
    pub scheduled_at: String,
}

/// A stream of future occurrences. A pending read can return late after
/// suspension. The next read skips intervening ticks and stays on the grid.
#[derive(Debug)]
pub struct ScheduleEventSource {
    schedule: Schedule,
    due: Option<Timestamp>,
    timer: Option<Pin<Box<Sleep>>>,
}

impl ScheduleEventSource {
    /// Arm the first occurrence strictly after opening, without spawning a task.
    pub fn new(schedule: Schedule) -> Self {
        Self {
            due: schedule.next(Timestamp::now()),
            schedule,
            timer: None,
        }
    }

    /// Release the timer and end the stream.
    pub fn close(&mut self) {
        self.timer = None;
        self.due = None;
    }

    fn take_due(&mut self, now: Timestamp) -> Option<ScheduleEvent> {
        let due = self.due.filter(|&due| due <= now)?;
        self.due = self.schedule.next(now);
        Some(ScheduleEvent {
            kind: ScheduleEventKind::ScheduleDue,
            scheduled_at: due.to_string(),
        })
    }
}

impl Stream for ScheduleEventSource {
    type Item = Result<ScheduleEvent, ToolError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            let Some(due) = self.due else {
                return Poll::Ready(None);
            };
            let now = Timestamp::now();
            if let Some(event) = self.take_due(now) {
                self.timer = None;
                return Poll::Ready(Some(Ok(event)));
            }
            // Tokio timers use monotonic time. Check the wall clock again
            // after a suspend or clock correction, even for long waits.
            let timer = self.timer.get_or_insert_with(|| {
                let cap = Duration::from_secs(60);
                Box::pin(sleep(Duration::try_from(due - now).unwrap_or(cap).min(cap)))
            });
            std::task::ready!(timer.as_mut().poll(cx));
            self.timer = None;
        }
    }
}

#[cfg(test)]
mod tests;
