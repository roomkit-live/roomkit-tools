//! The only native boundary. Each blocking query owns one store and copies
//! out plain Rust values. No `EventKit` objects cross threads or escape a callback.
#![expect(unsafe_code, reason = "EventKit has no safe Rust interface")]

use crate::{CalendarEvent, ReminderItem, bounded, invalid};
use block2::RcBlock;
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::Bool,
};
use objc2_event_kit::{
    EKAuthorizationStatus, EKEntityType, EKEventStatus, EKEventStore, EKReminder,
};
use objc2_foundation::{NSArray, NSCalendar, NSDate, NSDateComponentUndefined, NSError};
use roomkit_tools_core::ToolError;
use std::{
    panic::AssertUnwindSafe,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

pub(crate) async fn query<T: Send + 'static>(
    work: impl FnOnce(&CancellationToken) -> Result<T, ToolError> + Send + 'static,
    cancel: &CancellationToken,
) -> Result<T, ToolError> {
    let token = cancel.child_token();
    let _guard = token.clone().drop_guard();
    bounded(
        async move {
            tokio::task::spawn_blocking(move || {
                autoreleasepool(|_| {
                    objc2::exception::catch(AssertUnwindSafe(|| {
                        if token.is_cancelled() {
                            return Err(ToolError::Cancelled);
                        }
                        work(&token)
                    }))
                    .map_err(|_| failure())?
                })
            })
            .await
            .map_err(|_| failure())?
        },
        cancel,
    )
    .await
}

fn failure() -> ToolError {
    ToolError::UnsupportedResource("Could not read the macOS event store".into())
}

fn wait<T>(response: &Receiver<T>, cancel: &CancellationToken) -> Result<T, ToolError> {
    let started = Instant::now();
    loop {
        if cancel.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        if started.elapsed() >= Duration::from_secs(30) {
            return Err(ToolError::LimitExceeded("macOS lookup timed out".into()));
        }
        match response.recv_timeout(Duration::from_millis(100)) {
            Ok(value) => return Ok(value),
            Err(RecvTimeoutError::Timeout) => (),
            Err(RecvTimeoutError::Disconnected) => return Err(failure()),
        }
    }
}

fn store(
    kind: EKEntityType,
    cancel: &CancellationToken,
) -> Result<Retained<EKEventStore>, ToolError> {
    // SAFETY: These are EventKit's two supported entity types. The store
    // stays on this worker and outlives all operations on it.
    let status = unsafe { EKEventStore::authorizationStatusForEntityType(kind) };
    let store = unsafe { EKEventStore::new() };
    if status == EKAuthorizationStatus::FullAccess {
        return Ok(store);
    }
    if status == EKAuthorizationStatus::NotDetermined {
        let (send, receive) = mpsc::sync_channel(1);
        let handler = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
            let _ = send.try_send(granted.as_bool());
        });
        // SAFETY: The block owns its sender and may run on any queue. EventKit
        // copies the completion block. Its raw pointer is valid throughout the call.
        unsafe {
            let block = RcBlock::as_ptr(&handler);
            if objc2::available!(macos = 14.0) {
                if kind == EKEntityType::Event {
                    store.requestFullAccessToEventsWithCompletion(block);
                } else {
                    store.requestFullAccessToRemindersWithCompletion(block);
                }
            } else {
                #[expect(deprecated, reason = "The full-access methods require macOS 14")]
                store.requestAccessToEntityType_completion(kind, block);
            }
        }
        if wait(&receive, cancel)? {
            return Ok(store);
        }
    }
    let service = if kind == EKEntityType::Event {
        "Calendars"
    } else {
        "Reminders"
    };
    Err(ToolError::AccessRefused(format!(
        "Allow access to {service} in System Settings → Privacy & Security."
    )))
}

// Compute each midnight separately. Local days need not be 24 hours long.
fn bounds(day: Date, zone: &TimeZone) -> Result<(Retained<NSDate>, Retained<NSDate>), ToolError> {
    let midnight = |date: Date| {
        let stamp = zone
            .to_timestamp(date.at(0, 0, 0, 0))
            .map_err(|_| invalid())?;
        Ok::<_, ToolError>(NSDate::dateWithTimeIntervalSince1970(
            stamp.as_duration().as_secs_f64(),
        ))
    };
    Ok((
        midnight(day)?,
        midnight(day.tomorrow().map_err(|_| invalid())?)?,
    ))
}

fn local(date: &NSDate, zone: &TimeZone, all_day: bool) -> Result<String, ToolError> {
    let time = Timestamp::from_duration(
        jiff::SignedDuration::try_from_secs_f64(date.timeIntervalSince1970())
            .map_err(|_| invalid())?,
    )
    .map_err(|_| invalid())?;
    let dt = zone.to_datetime(time);
    Ok(if all_day {
        dt.date().to_string()
    } else {
        dt.strftime("%Y-%m-%dT%H:%M").to_string()
    })
}

fn title(text: String, fallback: &str) -> String {
    if text.trim().is_empty() {
        fallback.to_owned()
    } else {
        text
    }
}

pub(crate) fn events(
    day: Date,
    cancel: &CancellationToken,
) -> Result<Vec<CalendarEvent>, ToolError> {
    let zone = TimeZone::try_system().map_err(|_| failure())?;
    let (start, end) = bounds(day, &zone)?;
    let store = store(EKEntityType::Event, cancel)?;
    // SAFETY: Both dates are live and ordered. The predicate is from this
    // same authorized store. The returned array retains the events we read.
    unsafe {
        let predicate = store.predicateForEventsWithStartDate_endDate_calendars(&start, &end, None);
        let events = store.eventsMatchingPredicate(&predicate);
        events
            .iter()
            .filter(|item| item.status() != EKEventStatus::Canceled)
            .map(|item| {
                let all_day = item.isAllDay();
                Ok(CalendarEvent {
                    title: title(item.title().to_string(), "Untitled event"),
                    start: local(&item.startDate(), &zone, all_day)?,
                    end: local(&item.endDate(), &zone, all_day)?,
                    location: item.location().map(|s| s.to_string()),
                })
            })
            .collect()
    }
}

fn copy_reminders(
    items: &NSArray<EKReminder>,
    zone: &TimeZone,
) -> Result<Vec<ReminderItem>, ToolError> {
    let calendar = NSCalendar::currentCalendar();
    let mut rows = Vec::new();
    for item in items {
        // SAFETY: EventKit supplied live reminders in its completion array.
        // All reads and copies happen before the block returns.
        let (title, components) = unsafe {
            if item.isCompleted() {
                continue;
            }
            (
                title(item.title().to_string(), "Untitled reminder"),
                item.dueDateComponents(),
            )
        };
        let due = components
            .map(|parts| {
                let date = calendar.dateFromComponents(&parts).ok_or_else(invalid)?;
                local(&date, zone, parts.hour() == NSDateComponentUndefined)
            })
            .transpose()?;
        rows.push(ReminderItem { title, due });
    }
    Ok(rows)
}

pub(crate) fn reminders(
    day: Option<Date>,
    cancel: &CancellationToken,
) -> Result<Vec<ReminderItem>, ToolError> {
    let zone = TimeZone::try_system().map_err(|_| failure())?;
    let range = day.map(|d| bounds(d, &zone)).transpose()?;
    let store = store(EKEntityType::Reminder, cancel)?;
    let (send, receive) = mpsc::sync_channel(1);
    let handler = RcBlock::new(move |raw: *mut NSArray<EKReminder>| {
        let result = objc2::exception::catch(AssertUnwindSafe(|| {
            // SAFETY: EventKit gives the block a nullable array borrowed
            // for this invocation. Only owned strings leave the callback.
            let items = unsafe { raw.as_ref() }.ok_or_else(failure)?;
            copy_reminders(items, &zone)
        }))
        .unwrap_or_else(|_| Err(failure()));
        drop(send.try_send(result));
    });
    // SAFETY: The dates outlive the predicate creation. The predicate and
    // cancellation handle belong to this store. The block owns its captures.
    let request = unsafe {
        let predicate = store.predicateForIncompleteRemindersWithDueDateStarting_ending_calendars(
            range.as_ref().map(|(s, _)| &**s),
            range.as_ref().map(|(_, e)| &**e),
            None,
        );
        store.fetchRemindersMatchingPredicate_completion(&predicate, &handler)
    };
    match wait(&receive, cancel) {
        Ok(result) => result,
        Err(err) => {
            // SAFETY: The request was obtained from the same live store.
            unsafe {
                store.cancelFetchRequest(&request);
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_midnights_follow_the_clock_change() {
        let zone = TimeZone::get("America/Toronto").unwrap();
        for (day, hours) in [("2026-03-08", 23), ("2026-11-01", 25)] {
            let (start, end) = bounds(day.parse().unwrap(), &zone).unwrap();
            let seconds = end.timeIntervalSince1970() - start.timeIntervalSince1970();
            assert!((seconds - f64::from(hours * 3600)).abs() < 0.1);
            assert_eq!(local(&start, &zone, true).unwrap(), day);
            assert_eq!(local(&start, &zone, false).unwrap(), format!("{day}T00:00"));
        }
    }
}
