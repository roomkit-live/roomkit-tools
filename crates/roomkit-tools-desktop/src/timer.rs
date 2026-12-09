//! Timers this application runs, each ending with a notification.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use roomkit_tools_core::ToolError;
use tokio_util::sync::CancellationToken;

use crate::local::Session;
use crate::{linux, macos};

/// Timers running at once in one desktop.
pub(crate) const MAX_TIMERS: usize = 20;

/// The running timers of one desktop. They stop when the last clone of the
/// desktop is dropped.
#[derive(Debug, Default)]
pub(crate) struct Timers {
    stop: CancellationToken,
    running: Arc<AtomicUsize>,
}

impl Drop for Timers {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// A running timer's place, given back when it ends or stops.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Timers {
    /// Run a timer of `seconds`, then show `title` and `message` as a
    /// notification, its program bounded by `notify_within`.
    pub(crate) fn start(
        &self,
        seconds: u32,
        title: String,
        message: String,
        session: Session,
        notify_within: Duration,
    ) -> Result<(), ToolError> {
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| {
            ToolError::UnsupportedResource(
                "A timer of this application needs a Tokio runtime.".into(),
            )
        })?;
        let running = Arc::clone(&self.running);
        let mut count = running.load(Ordering::SeqCst);
        loop {
            if count >= MAX_TIMERS {
                return Err(ToolError::LimitExceeded(format!(
                    "{MAX_TIMERS} timers are already running"
                )));
            }
            match running.compare_exchange_weak(
                count,
                count + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break,
                Err(actual) => count = actual,
            }
        }
        let slot = Slot(running);
        let stop = self.stop.clone();
        runtime.spawn(async move {
            let _slot = slot;
            tokio::select! {
                () = stop.cancelled() => {}
                () = tokio::time::sleep(Duration::from_secs(u64::from(seconds))) => {
                    let deadline = Instant::now() + notify_within;
                    // Nobody waits for the notification: a failure has no one to tell.
                    drop(match session {
                        Session::MacOs => macos::notify(&title, &message, deadline, &stop).await,
                        Session::X11 | Session::Wayland => {
                            linux::notify(&title, &message, deadline, &stop).await
                        }
                    });
                }
            }
        });
        Ok(())
    }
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

    #[test]
    fn lengths_read_as_a_clock_shows_them() {
        assert_eq!(clock(5), "0:05");
        assert_eq!(clock(300), "5:00");
        assert_eq!(clock(90), "1:30");
        assert_eq!(clock(5400), "1:30:00");
        assert_eq!(clock(86_400), "24:00:00");
    }

    #[tokio::test]
    async fn timers_are_counted_and_stop_with_their_desktop() {
        let timers = Timers::default();
        for _ in 0..MAX_TIMERS {
            timers
                .start(
                    3600,
                    "t".into(),
                    String::new(),
                    Session::X11,
                    Duration::from_secs(1),
                )
                .unwrap();
        }
        let over = timers.start(
            3600,
            "t".into(),
            String::new(),
            Session::X11,
            Duration::from_secs(1),
        );
        assert!(matches!(over, Err(ToolError::LimitExceeded(_))));
        let running = Arc::clone(&timers.running);
        drop(timers);
        for _ in 0..100 {
            if running.load(Ordering::SeqCst) == 0 {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the timers outlived their desktop");
    }
}
