//! Timers this application runs, each ending with a notification.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use roomkit_tools_core::ToolError;
use tokio_util::sync::CancellationToken;

use crate::TimerInfo;
use crate::local::Session;
use crate::{linux, macos};

/// Timers running at once in one desktop.
pub(crate) const MAX_TIMERS: usize = 20;

/// The longest a timer sleeps before it reads the wall clock again. Tokio's
/// clock stops while the computer sleeps; the wall clock does not, so a timer
/// that ended during sleep rings within this time of waking.
const STEP: Duration = Duration::from_secs(5);

/// The running timers of one desktop, by number. They stop when the last
/// clone of the desktop is dropped.
#[derive(Debug, Default)]
pub(crate) struct Timers {
    stop: CancellationToken,
    state: Arc<Mutex<State>>,
}

#[derive(Debug, Default)]
struct State {
    last: u64,
    running: BTreeMap<u64, Running>,
}

#[derive(Debug)]
struct Running {
    seconds: u32,
    label: Option<String>,
    ends: SystemTime,
    cancel: CancellationToken,
}

impl Running {
    fn info(&self, id: u64, now: SystemTime) -> TimerInfo {
        let left = self.ends.duration_since(now).unwrap_or_default();
        // Rounded up: a timer with half a second left still shows 0:01.
        let seconds = left.as_secs() + u64::from(left.subsec_nanos() > 0);
        TimerInfo {
            id,
            seconds: self.seconds,
            label: self.label.clone(),
            remaining_seconds: u32::try_from(seconds).unwrap_or(u32::MAX),
        }
    }
}

impl Drop for Timers {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// A running timer's entry, removed when it ends, is cancelled or stops.
struct Entry {
    state: Arc<Mutex<State>>,
    id: u64,
}

impl Drop for Entry {
    fn drop(&mut self) {
        lock(&self.state).running.remove(&self.id);
    }
}

/// The state, also after a panic elsewhere: it holds no invariant a panic breaks.
fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Timers {
    /// Run a timer of `seconds`, then show `title` and the label as a
    /// notification, its program bounded by `notify_within`. Returns the
    /// timer's number.
    pub(crate) fn start(
        &self,
        seconds: u32,
        title: String,
        label: Option<String>,
        session: Session,
        notify_within: Duration,
    ) -> Result<u64, ToolError> {
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| {
            ToolError::UnsupportedResource(
                "A timer of this application needs a Tokio runtime.".into(),
            )
        })?;
        let ends = SystemTime::now() + Duration::from_secs(u64::from(seconds));
        let cancel = self.stop.child_token();
        let id = {
            let mut state = lock(&self.state);
            if state.running.len() >= MAX_TIMERS {
                return Err(ToolError::LimitExceeded(format!(
                    "{MAX_TIMERS} timers are already running"
                )));
            }
            state.last += 1;
            let id = state.last;
            state.running.insert(
                id,
                Running {
                    seconds,
                    label: label.clone(),
                    ends,
                    cancel: cancel.clone(),
                },
            );
            id
        };
        let entry = Entry {
            state: Arc::clone(&self.state),
            id,
        };
        let message = label.unwrap_or_default();
        let ring = async move {
            while let Ok(left) = ends.duration_since(SystemTime::now())
                && !left.is_zero()
            {
                tokio::time::sleep(left.min(STEP)).await;
            }
        };
        runtime.spawn(async move {
            tokio::select! {
                () = cancel.cancelled() => {}
                () = ring => {
                    // Listed no more once it rings.
                    drop(entry);
                    let deadline = Instant::now() + notify_within;
                    // Nobody waits for the notification: a failure has no one to tell.
                    drop(match session {
                        Session::MacOs => macos::notify(&title, &message, deadline, &cancel).await,
                        Session::X11 | Session::Wayland => {
                            linux::notify(&title, &message, deadline, &cancel).await
                        }
                        #[cfg(windows)]
                        Session::Windows => crate::win::notify(&title, &message).await,
                    });
                }
            }
        });
        Ok(id)
    }

    /// The running timers, by number.
    pub(crate) fn list(&self) -> Vec<TimerInfo> {
        let now = SystemTime::now();
        lock(&self.state)
            .running
            .iter()
            .map(|(id, timer)| timer.info(*id, now))
            .collect()
    }

    /// Cancel timer `id`, or the only one running when `id` is `None`.
    pub(crate) fn cancel(&self, id: Option<u64>) -> Result<TimerInfo, ToolError> {
        let now = SystemTime::now();
        let mut state = lock(&self.state);
        let id = match id {
            Some(id) if state.running.contains_key(&id) => id,
            Some(id) => {
                return Err(ToolError::InvalidInput(format!(
                    "No timer {id} of this application is running; timer_list lists them."
                )));
            }
            None => match state.running.keys().copied().collect::<Vec<_>>().as_slice() {
                [] => {
                    return Err(ToolError::InvalidInput(
                        "No timer of this application is running.".into(),
                    ));
                }
                [only] => *only,
                several => {
                    let names: Vec<String> = several
                        .iter()
                        .filter_map(|id| state.running.get(id).map(|timer| timer.info(*id, now)))
                        .map(|info| describe(&info))
                        .collect();
                    return Err(ToolError::InvalidInput(format!(
                        "Several timers are running: {}. Give the id of the one to cancel.",
                        names.join("; ")
                    )));
                }
            },
        };
        let timer = state
            .running
            .remove(&id)
            .ok_or_else(|| ToolError::InvalidInput("The timer has just ended.".into()))?;
        timer.cancel.cancel();
        Ok(timer.info(id, now))
    }
}

/// "1 (pasta): 4:12 left of 5:00".
pub(crate) fn describe(info: &TimerInfo) -> String {
    let label = info
        .label
        .as_ref()
        .map(|label| format!(" ({label})"))
        .unwrap_or_default();
    format!(
        "{}{label}: {} left of {}",
        info.id,
        clock(info.remaining_seconds),
        clock(info.seconds)
    )
}

/// A length as a clock shows it: "0:05", "5:00", "1:30:00".
pub(crate) fn clock(seconds: u32) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(timers: &Timers, seconds: u32, label: Option<&str>) -> Result<u64, ToolError> {
        timers.start(
            seconds,
            "t".into(),
            label.map(str::to_owned),
            Session::X11,
            Duration::from_secs(1),
        )
    }

    #[test]
    fn lengths_read_as_a_clock_shows_them() {
        assert_eq!(clock(5), "0:05");
        assert_eq!(clock(300), "5:00");
        assert_eq!(clock(90), "1:30");
        assert_eq!(clock(5400), "1:30:00");
        assert_eq!(clock(86_400), "24:00:00");
    }

    #[tokio::test]
    async fn timers_are_numbered_listed_and_cancelled() {
        let timers = Timers::default();
        assert!(matches!(
            timers.cancel(None),
            Err(ToolError::InvalidInput(_))
        ));
        let pasta = start(&timers, 300, Some("pasta")).unwrap();
        assert_eq!(pasta, 1);
        let listed = timers.list();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].seconds, listed[0].remaining_seconds), (300, 300));
        assert_eq!(describe(&listed[0]), "1 (pasta): 5:00 left of 5:00");
        let tea = start(&timers, 180, None).unwrap();
        let Err(ToolError::InvalidInput(several)) = timers.cancel(None) else {
            panic!("two timers need an id");
        };
        assert!(
            several.contains("1 (pasta)") && several.contains("2: 3:00"),
            "{several}"
        );
        assert!(matches!(
            timers.cancel(Some(9)),
            Err(ToolError::InvalidInput(_))
        ));
        assert_eq!(timers.cancel(Some(tea)).unwrap().id, tea);
        assert_eq!(timers.cancel(None).unwrap().label.as_deref(), Some("pasta"));
        assert_eq!(timers.list(), Vec::new());
        // Numbers are not given twice.
        assert_eq!(start(&timers, 60, None).unwrap(), 3);
    }

    #[tokio::test]
    async fn timers_are_counted_and_stop_with_their_desktop() {
        let timers = Timers::default();
        for _ in 0..MAX_TIMERS {
            start(&timers, 3600, None).unwrap();
        }
        assert!(matches!(
            start(&timers, 3600, None),
            Err(ToolError::LimitExceeded(_))
        ));
        let state = Arc::clone(&timers.state);
        drop(timers);
        for _ in 0..100 {
            if lock(&state).running.is_empty() {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the timers outlived their desktop");
    }
}
