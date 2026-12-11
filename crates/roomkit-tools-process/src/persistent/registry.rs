//! Retained job records and the registry that owns them.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use roomkit_tools_core::ToolError;
use tokio::process::ChildStdin;
use tokio::sync::{Mutex, watch};
use tokio_util::sync::CancellationToken;

use crate::ProcessStatus;
use crate::journal::Journal;
#[cfg(unix)]
use crate::{ProcessLimits, ProcessState};

#[derive(Debug)]
pub(crate) struct Record {
    pub(crate) status: ProcessStatus,
    pub(crate) stdout: Journal,
    pub(crate) stderr: Journal,
    pub(crate) stdout_archive: Option<crate::output::View>,
    pub(crate) stderr_archive: Option<crate::output::View>,
    /// Signalled after each captured write and at each stream's end.
    pub(crate) output: watch::Sender<()>,
}

impl Record {
    /// Whether a read at `input`'s offsets has something to show at once:
    /// bytes past an offset, or an offset past its stream's end, which the
    /// read refuses rather than waits on.
    pub(crate) fn ready_for(&self, input: &crate::ProcessReadInput) -> bool {
        self.stdout.total != input.stdout_offset || self.stderr.total != input.stderr_offset
    }

    pub(crate) fn status(&self) -> ProcessStatus {
        let mut status = self.status.clone();
        status.stdout_bytes = self.stdout.total;
        status.stderr_bytes = self.stderr.total;
        status.stdout_retained_from = self.stdout.first();
        status.stderr_retained_from = self.stderr.first();
        status.stdout_archive = self
            .stdout_archive
            .as_ref()
            .map(crate::output::View::snapshot);
        status.stderr_archive = self
            .stderr_archive
            .as_ref()
            .map(crate::output::View::snapshot);
        status
    }
}

#[derive(Debug)]
pub(crate) struct Entry {
    /// The trusted owner, `None` for the standalone one.
    pub(crate) owner: Option<String>,
    pub(crate) command: String,
    pub(crate) started: Instant,
    pub(crate) finished: OnceLock<Duration>,
    pub(crate) record: Arc<Mutex<Record>>,
    pub(crate) stdin: Mutex<Option<ChildStdin>>,
    pub(crate) stop: CancellationToken,
    /// Cancelled when the session is detached: the job is let go, still running.
    #[cfg(unix)]
    pub(crate) detach: CancellationToken,
    pub(crate) done: watch::Receiver<bool>,
}

impl Entry {
    /// When the job finished, as its status reads: what `forget` checks.
    #[cfg(unix)]
    fn finished_at(&self) -> Option<Instant> {
        self.started.checked_add(*self.finished.get()?)
    }
}

#[derive(Debug, Default)]
pub(super) struct Registry {
    pub(super) next_id: u64,
    pub(super) entries: BTreeMap<String, Arc<Entry>>,
    /// The numbers of the identifiers each owner's records were released
    /// under, at a quota or forgotten: a later call names them as such, to
    /// that owner alone. Kept until the owner closes: a closed session
    /// refuses every call first.
    released: BTreeMap<Option<String>, BTreeSet<u64>>,
}

/// The number of a process identifier, `p<n>` as the session writes it.
fn number(id: &str) -> Option<u64> {
    let number = id.strip_prefix('p')?.parse().ok()?;
    (format!("p{number}") == id).then_some(number)
}

impl Registry {
    /// Release the record `id`, as at a quota or by `forget`: it is gone,
    /// and its owner is told so if it names it again.
    pub(super) fn release(&mut self, id: &str) -> Option<Arc<Entry>> {
        let entry = self.entries.remove(id)?;
        if let Some(number) = number(id) {
            let owner = entry.owner.clone();
            self.released.entry(owner).or_default().insert(number);
        }
        Some(entry)
    }

    /// Forget which identifiers `owner`'s released records had.
    pub(super) fn close_owner(&mut self, owner: Option<&str>) {
        self.released.remove(&owner.map(str::to_owned));
    }

    /// The refusal of `id`, which `owner` has no record under: released, if
    /// its record was, otherwise unknown. Another owner's identifier, past
    /// or present, is unknown.
    pub(super) fn missing(&self, owner: Option<&str>, id: &str) -> ToolError {
        let released = number(id).is_some_and(|number| {
            self.released
                .get(&owner.map(str::to_owned))
                .is_some_and(|numbers| numbers.contains(&number))
        });
        ToolError::AccessRefused(if released {
            format!(
                "{id} was released: a finished process makes room at the quota or when \
                 forgotten; its archives, if any, remain readable with output_read"
            )
        } else {
            "unknown process in this owner scope".into()
        })
    }

    #[cfg(unix)]
    fn held(&self, owner: Option<&str>) -> usize {
        self.entries
            .values()
            .filter(|entry| entry.owner.as_deref() == owner)
            .count()
    }

    /// The records to release for one more job of `owner` to fit the quotas,
    /// as `forget` would, their archives kept: those that finished first.
    /// At the owner's quota they are the owner's own; at the session's, the
    /// session's, whoever owns them, so that the finished jobs of other
    /// owners never keep a new one from starting. The latest end is the one
    /// a model goes back to, told of it. A job still running is never
    /// released.
    #[cfg(unix)]
    fn room_for(&self, owner: Option<&str>, limits: ProcessLimits) -> Vec<String> {
        let mut finished: Vec<_> = self
            .entries
            .iter()
            .filter_map(|(id, entry)| Some((entry.finished_at()?, id, entry)))
            .collect();
        finished.sort_unstable_by_key(|(at, id, _)| (*at, *id));
        let over_its_own = self.held(owner) + 1;
        let over_its_own = over_its_own.saturating_sub(limits.max_processes_per_owner);
        // The owner's own first: they make room in the session too.
        let own = finished
            .iter()
            .filter(|(_, _, entry)| entry.owner.as_deref() == owner);
        let mut releasing: Vec<String> = own
            .take(over_its_own)
            .map(|(_, id, _)| (*id).clone())
            .collect();
        let over_the_session = self.entries.len() + 1 - releasing.len();
        let over_the_session = over_the_session.saturating_sub(limits.max_processes);
        let others = finished
            .iter()
            .map(|(_, id, _)| *id)
            .filter(|id| !releasing.contains(id));
        let others: Vec<String> = others.take(over_the_session).cloned().collect();
        releasing.extend(others);
        releasing
    }

    /// The next identifier number for `owner`, within the host quotas, and
    /// the records to release for it once it is committed: a start that
    /// fails before then releases nothing.
    #[cfg(unix)]
    pub(super) fn admit(
        &self,
        owner: Option<&str>,
        limits: ProcessLimits,
    ) -> Result<(u64, Vec<String>), ToolError> {
        let releasing = self.room_for(owner, limits);
        let own = |id: &&String| {
            let entry = self.entries.get(*id);
            entry.is_some_and(|entry| entry.owner.as_deref() == owner)
        };
        let own = releasing.iter().filter(own).count();
        if self.held(owner) - own >= limits.max_processes_per_owner {
            return Err(ToolError::LimitExceeded(format!(
                "process quota of {} reached: every process of this conversation still runs; \
                 stop one with process_stop",
                limits.max_processes_per_owner
            )));
        }
        if self.entries.len() - releasing.len() >= limits.max_processes {
            return Err(ToolError::LimitExceeded(format!(
                "session process quota of {} reached: every process of the session still runs",
                limits.max_processes
            )));
        }
        let next = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| ToolError::LimitExceeded("process identifiers exhausted".into()))?;
        Ok((next, releasing))
    }

    /// Retained entries that `keep` selects, in creation order.
    pub(super) fn ordered(&self, keep: impl Fn(&Entry) -> bool) -> Vec<Arc<Entry>> {
        let mut entries: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| keep(entry))
            .collect();
        entries.sort_by_key(|&(id, _)| roomkit_tools_core::identifiers::creation_order(id));
        entries
            .into_iter()
            .map(|(_, entry)| Arc::clone(entry))
            .collect()
    }
}

/// The status of a process that has just started.
#[cfg(unix)]
pub(crate) fn initial_status(process_id: String, cwd: String, timeout_ms: u64) -> ProcessStatus {
    ProcessStatus {
        process_id,
        cwd,
        state: ProcessState::Running,
        end: None,
        exit_code: None,
        signal: None,
        timeout_ms,
        output_complete: false,
        stdin_closed: false,
        stdout_bytes: 0,
        stderr_bytes: 0,
        stdout_retained_from: 0,
        stderr_retained_from: 0,
        error: None,
        stdout_archive: None,
        stderr_archive: None,
    }
}
