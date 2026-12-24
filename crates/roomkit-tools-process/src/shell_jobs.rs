//! The background jobs a shell command leaves running, followed until they
//! end so that the host is told.
//!
//! A command's jobs share its process group, a job object on Windows: the
//! group is empty once every job ended. The jobs are not the host's
//! children, so nothing signals their end: the group is checked every
//! [`POLL`]. A job that leaves a Unix group (`setsid`, a daemon) is not
//! followed, while none leaves a Windows one; members under other
//! credentials (`sudo -b`) keep the group running.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::ends::Ends;
use crate::platform::Jobs;
use crate::{JobEnd, ProcessEnd};

/// How often a followed group is checked.
const POLL: Duration = Duration::from_millis(250);

/// How long [`ShellJobs::close`] waits for the groups it stops.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// A shell tool's followed jobs, shared by its clones.
#[derive(Debug)]
pub(crate) struct ShellJobs {
    pub(crate) ends: Ends,
    /// Cancelled by close and detach: following stops.
    closed: CancellationToken,
    /// Cancelled by detach, before `closed`: the groups are let go.
    detached: CancellationToken,
    /// How many groups are followed.
    followed: watch::Sender<usize>,
}

impl Default for ShellJobs {
    fn default() -> Self {
        Self {
            ends: Ends::new(),
            closed: CancellationToken::new(),
            detached: CancellationToken::new(),
            followed: watch::channel(0).0,
        }
    }
}

impl ShellJobs {
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.is_cancelled()
    }

    /// Stop following; stop every followed group unless `detach`, then wait
    /// [`CLOSE_WAIT`] at most for them. Whether every group was let go.
    pub(crate) async fn close(&self, detach: bool) -> bool {
        if detach {
            self.detached.cancel();
        }
        self.closed.cancel();
        let mut followed = self.followed.subscribe();
        let finished = tokio::time::timeout(CLOSE_WAIT, followed.wait_for(|count| *count == 0))
            .await
            .is_ok();
        self.ends.close();
        finished
    }
}

/// The end told of the jobs that `command`, run by `owner` in `cwd` (as
/// results name it), leaves running: they end by themselves.
pub(crate) fn left_running(owner: Option<String>, command: String, cwd: String) -> JobEnd {
    JobEnd {
        owner,
        tool: crate::JobTool::Shell,
        process_id: None,
        command,
        cwd,
        end: ProcessEnd::Exited,
        exit_code: None,
        signal: None,
        elapsed_ms: 0,
    }
}

impl ShellJobs {
    /// Follow the group `left` that a command that started at `started` left
    /// running, until it ends; `end` is told then. A group already empty
    /// left no job: nothing is told.
    pub(crate) fn follow(self: &Arc<Self>, left: Jobs, end: JobEnd, started: Instant) {
        if !left.running() {
            return;
        }
        // A command that returned as the tool closed: its jobs go as
        // the others went, untold.
        if self.closed.is_cancelled() {
            if !self.detached.is_cancelled() {
                left.stop();
            }
            return;
        }
        self.followed.send_modify(|count| *count += 1);
        tokio::spawn(Arc::clone(self).watch(left, end, started));
    }

    async fn watch(self: Arc<Self>, left: Jobs, mut end: JobEnd, started: Instant) {
        // On Windows, what a shell itself leaves, such as its console, ends
        // right after it: a group empty by the first check held no job.
        let mut held_a_job = !cfg!(windows);
        let ended = loop {
            tokio::select! {
                biased;
                () = self.closed.cancelled() => break false,
                () = tokio::time::sleep(POLL) => {}
            }
            if left.running() {
                held_a_job = true;
            } else if held_a_job {
                break true;
            } else {
                self.followed.send_modify(|count| *count -= 1);
                return;
            }
        };
        if ended {
            end.end = ProcessEnd::Exited;
        } else if self.detached.is_cancelled() {
            self.followed.send_modify(|count| *count -= 1);
            return;
        } else {
            end.end = stop(&left).await;
        }
        end.elapsed_ms = crate::ends::millis(started.elapsed());
        self.ends.send(&end);
        self.followed.send_modify(|count| *count -= 1);
    }
}

/// Stop the group `left` and wait for it to empty: `stopped`, or `failed`
/// when members the host may not signal run on.
async fn stop(left: &Jobs) -> ProcessEnd {
    left.stop();
    let deadline = Instant::now() + CLOSE_WAIT;
    while left.running() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    if left.running() {
        ProcessEnd::Failed
    } else {
        ProcessEnd::Stopped
    }
}
