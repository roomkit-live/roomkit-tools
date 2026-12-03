use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use roomkit_tools_core::ToolError;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, ChildStderr, ChildStdout};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::journal::Journal;
use crate::persistent::{Entry, Record};
use crate::shell_jobs::ShellJobs;
use crate::unix::Group;
use crate::{CommandEnv, ProcessEnd, ProcessLimits, ProcessState, ProcessStatus};

/// A spawned command with its output pipes, ready for a session to adopt.
pub(crate) struct Spawned {
    // Drop the group before the child can be reaped by Tokio.
    pub(crate) group: Group,
    pub(crate) child: Child,
    pub(crate) stdout: ChildStdout,
    pub(crate) stderr: ChildStderr,
    /// When it started: its lifetime and its elapsed time count from then.
    pub(crate) started: Instant,
}

/// What a session gives each job it adopts.
pub(crate) struct Host<'a> {
    pub(crate) limits: ProcessLimits,
    pub(crate) outputs: Option<&'a crate::OutputStore>,
    /// Who is told the job's end.
    pub(crate) ends: &'a Arc<crate::ends::Ends>,
    pub(crate) stop: CancellationToken,
    pub(crate) detach: CancellationToken,
    /// Who follows the jobs a shell command leaves running once its shell
    /// exits on its own; `None` stops them with it.
    pub(crate) kept: Option<Arc<ShellJobs>>,
}

/// Spawn `command` in `cwd` with `env`, its stdin piped for the process
/// tools or closed for a shell command.
pub(crate) fn launch(
    command: &str,
    cwd: &Path,
    env: &CommandEnv,
    stdin: Stdio,
) -> Result<Spawned, ToolError> {
    let mut shell = crate::unix::shell_command(command, cwd, env, stdin);
    // The group stops every member on drop, the shell included; a detached
    // job's shell must outlive its dropped handle.
    shell.kill_on_drop(false);
    let (mut child, group) = crate::unix::spawn(shell, "spawn persistent process")?;
    let stdout = child.stdout.take().ok_or_else(missing_pipe)?;
    let stderr = child.stderr.take().ok_or_else(missing_pipe)?;
    Ok(Spawned {
        child,
        group,
        stdout,
        stderr,
        started: Instant::now(),
    })
}

/// Record `owner`'s spawned `command`, then capture and stop it in its own
/// task. Its stdin is the child's, if piped; a closed one shows as such.
pub(crate) fn adopt(
    mut spawned: Spawned,
    (owner, command): (Option<&str>, &str),
    mut status: ProcessStatus,
    host: Host<'_>,
) -> (Arc<Entry>, ProcessStatus) {
    let stdin = spawned.child.stdin.take();
    status.stdin_closed = stdin.is_none();
    let (done, receiver) = watch::channel(false);
    let outputs = host.outputs;
    let stdout_archive = outputs.map(|store| store.begin(owner));
    let stderr_archive = outputs.map(|store| store.begin(owner));
    let archive_timeout = outputs.map_or(0, crate::OutputStore::write_timeout_ms);
    status.stdout_archive = stdout_archive.as_ref().map(crate::output::Sink::snapshot);
    status.stderr_archive = stderr_archive.as_ref().map(crate::output::Sink::snapshot);
    let limits = host.limits;
    let entry = Arc::new(Entry {
        owner: owner.map(Into::into),
        command: command.into(),
        started: spawned.started,
        finished: std::sync::OnceLock::new(),
        record: Arc::new(Mutex::new(Record {
            status: status.clone(),
            stdout: Journal::new(limits.max_output_bytes),
            stderr: Journal::new(limits.max_output_bytes),
            stdout_archive: stdout_archive.as_ref().map(crate::output::Sink::view),
            stderr_archive: stderr_archive.as_ref().map(crate::output::Sink::view),
            output: watch::channel(()).0,
        })),
        stdin: Mutex::new(stdin),
        stop: host.stop,
        detach: host.detach,
        done: receiver,
    });
    tokio::spawn(run(
        spawned,
        Arc::clone(&entry),
        (done, Arc::clone(host.ends), host.kept),
        (stdout_archive, stderr_archive, archive_timeout),
    ));
    (entry, status)
}

fn missing_pipe() -> ToolError {
    ToolError::Io {
        operation: "open process pipe",
        source: std::io::Error::other("missing pipe"),
    }
}

async fn drain(
    stream: &mut (impl AsyncRead + Unpin),
    record: &Mutex<Record>,
    stdout: bool,
    mut archive: Option<crate::output::Sink>,
) -> std::io::Result<()> {
    let mut bytes = vec![0; 8192];
    loop {
        if let Some(archive) = &mut archive {
            archive.flush_pending().await;
        }
        let count = stream.read(&mut bytes).await?;
        let mut record = record.lock().await;
        let journal = if stdout {
            &mut record.stdout
        } else {
            &mut record.stderr
        };
        if count == 0 {
            journal.eof = true;
            if let Some(archive) = &mut archive {
                archive.end(true);
            }
            record.output.send_replace(());
            return Ok(());
        }
        if let Some(chunk) = bytes.get(..count) {
            journal.push(chunk)?;
            if let Some(archive) = &mut archive {
                archive.push(chunk);
            }
        }
        record.output.send_replace(());
    }
}

async fn run(
    spawned: Spawned,
    entry: Arc<Entry>,
    (done, ends, kept): (
        watch::Sender<bool>,
        Arc<crate::ends::Ends>,
        Option<Arc<ShellJobs>>,
    ),
    archives: (
        Option<crate::output::Sink>,
        Option<crate::output::Sink>,
        u64,
    ),
) {
    let Spawned {
        mut child,
        mut group,
        stdout,
        stderr,
        ..
    } = spawned;
    let (stdout_archive, stderr_archive, archive_timeout) = archives;
    let timeout = entry.record.lock().await.status.timeout_ms;
    // From the command's start, which a shell command moved here preceded.
    let deadline = tokio::time::Instant::from_std(entry.started) + Duration::from_millis(timeout);
    let record = Arc::clone(&entry.record);
    let (capture, capture_failed, release) =
        spawn_capture(stdout, stderr, record, (stdout_archive, stderr_archive));
    let (end, execution) = tokio::select! {
        biased;
        // First: closing the session after detaching it stops nothing.
        () = entry.detach.cancelled() => {
            return leave_running(child, group, (capture, release), &entry, done).await;
        }
        () = entry.stop.cancelled() => (ProcessEnd::Stopped, Ok(())),
        () = tokio::time::sleep_until(deadline) => (ProcessEnd::TimedOut, Ok(())),
        status = group.wait_exit(&mut child) => (ProcessEnd::Exited, status),
        () = capture_failed.cancelled() => (ProcessEnd::Failed, Err(std::io::Error::other("capture failed"))),
    };
    // A shell command's jobs outlive a shell that exits on its own when kept.
    let kept = kept.filter(|_| end == ProcessEnd::Exited && execution.is_ok());
    let (stopped, reaped, drained) =
        clean_up(&entry, (&mut child, group), (capture, release), kept).await;
    settle_archives(&entry, archive_timeout).await;
    let error = failure(&execution, &stopped, reaped.as_ref(), drained);
    publish(&entry, end, reaped, drained, error).await;
    // Told before `done`: a close that waited for the job has told its end.
    ends.send(&job_end(&entry).await);
    done.send_replace(true);
}

/// Stop the job's group and reap its shell, then drain what its pipes still
/// hold. A shell that exited on its own leaves the jobs `kept` follows
/// running instead, as in the foreground: pipes a job still holds once the
/// drain ends go to drainers that outlive the host.
async fn clean_up(
    entry: &Entry,
    (child, mut group): (&mut Child, Group),
    capture: (JoinHandle<Captured>, CancellationToken),
    kept: Option<Arc<ShellJobs>>,
) -> (
    std::io::Result<()>,
    Option<std::io::Result<ExitStatus>>,
    Drained,
) {
    // Release any pending stdin writer.
    entry.stop.cancel();
    let pgid = kept.as_ref().and_then(|_| group.release());
    let (stopped, reaped) = if kept.is_some() {
        (Ok(()), Some(child.wait().await))
    } else {
        group.stop_and_reap(child).await
    };
    entry.stdin.lock().await.take();
    let drained = finish_capture(capture, kept.is_some()).await;
    if let (Some(jobs), Some(pgid)) = (kept, pgid) {
        let cwd = entry.record.lock().await.status.cwd.clone();
        let end = crate::shell_jobs::left_running(entry.owner.clone(), entry.command.clone(), cwd);
        jobs.follow(pgid, end, entry.started);
    }
    (stopped, reaped, drained)
}

/// The end of `entry`'s job, which finished.
async fn job_end(entry: &Entry) -> crate::JobEnd {
    let status = entry.record.lock().await.status.clone();
    crate::JobEnd {
        owner: entry.owner.clone(),
        tool: crate::JobTool::Process,
        process_id: Some(status.process_id),
        command: entry.command.clone(),
        cwd: status.cwd,
        end: status.end.unwrap_or(ProcessEnd::Failed),
        exit_code: status.exit_code,
        signal: status.signal,
        elapsed_ms: crate::ends::millis(entry.finished.get().copied().unwrap_or_default()),
    }
}

/// Let a detached job go, still running: its group is no longer stopped,
/// its stdin closes, its output pipes go to drainers that outlive the host,
/// and its shell, spawned without `kill_on_drop`, is left to the runtime to
/// reap whenever it exits.
async fn leave_running(
    child: Child,
    mut group: Group,
    (capture, release): (JoinHandle<Captured>, CancellationToken),
    entry: &Entry,
    done: watch::Sender<bool>,
) {
    group.release();
    entry.stdin.lock().await.take();
    release.cancel();
    if let Ok(Captured::Released(stdout, stderr)) = capture.await {
        crate::unix::hand_off(stdout, stderr);
    }
    drop(child);
    done.send_replace(true);
}

/// How a capture task ended: both pipes drained to their end, or given back
/// when its job was let go.
enum Captured {
    Drained(std::io::Result<((), ())>),
    Released(ChildStdout, ChildStderr),
}

/// Capture both streams in their own task, which outlives the wait so that
/// stopping never discards bytes already read while their append awaits the
/// record lock. The first token is cancelled when capture fails; cancelling
/// the second makes the task give the pipes back.
fn spawn_capture(
    mut stdout: ChildStdout,
    mut stderr: ChildStderr,
    record: Arc<Mutex<Record>>,
    (stdout_archive, stderr_archive): (Option<crate::output::Sink>, Option<crate::output::Sink>),
) -> (JoinHandle<Captured>, CancellationToken, CancellationToken) {
    let capture_failed = CancellationToken::new();
    let failed = capture_failed.clone();
    let release = CancellationToken::new();
    let released = release.clone();
    let capture = tokio::spawn(async move {
        let drained = tokio::select! {
            biased;
            () = released.cancelled() => None,
            result = async {
                tokio::try_join!(
                    drain(&mut stdout, &record, true, stdout_archive),
                    drain(&mut stderr, &record, false, stderr_archive)
                )
            } => Some(result),
        };
        let Some(result) = drained else {
            return Captured::Released(stdout, stderr);
        };
        if result.is_err() {
            failed.cancel();
        }
        Captured::Drained(result)
    });
    (capture, capture_failed, release)
}

/// How output capture ended once the process was stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drained {
    /// Both pipes reached EOF.
    Complete,
    /// Reading a pipe failed.
    Failed,
    /// A pipe was still open after the drain deadline.
    CutShort,
}

/// Let capture drain what the pipes still hold. Escaped children can keep
/// inherited pipes open, so this waits at most 250 ms. Past it, the pipes
/// close, or, for `kept` jobs still writing to them, go to drainers: closed,
/// a job's next write would fail or kill it.
async fn finish_capture(
    (mut capture, release): (JoinHandle<Captured>, CancellationToken),
    kept: bool,
) -> Drained {
    let captured = match tokio::time::timeout(Duration::from_millis(250), &mut capture).await {
        Ok(captured) => captured,
        Err(_) if kept => {
            release.cancel();
            capture.await
        }
        Err(_) => {
            capture.abort();
            let _joined = capture.await;
            return Drained::CutShort;
        }
    };
    match captured {
        Ok(Captured::Drained(Ok(_))) => Drained::Complete,
        Ok(Captured::Drained(Err(_))) | Err(_) => Drained::Failed,
        Ok(Captured::Released(stdout, stderr)) => {
            crate::unix::hand_off(stdout, stderr);
            Drained::CutShort
        }
    }
}

/// Wait for both archives to settle, each up to the store's write deadline.
async fn settle_archives(entry: &Entry, timeout_ms: u64) {
    let (out_archive, err_archive) = {
        let record = entry.record.lock().await;
        (record.stdout_archive.clone(), record.stderr_archive.clone())
    };
    tokio::join!(
        async {
            if let Some(view) = out_archive {
                view.wait(timeout_ms).await;
            }
        },
        async {
            if let Some(view) = err_archive {
                view.wait(timeout_ms).await;
            }
        }
    );
}

/// The safe error a stopped job reports, if any, most severe first. A shell
/// that could not be stopped, as under other credentials, keeps running
/// outside cleanup.
fn failure(
    execution: &std::io::Result<()>,
    stopped: &std::io::Result<()>,
    reaped: Option<&std::io::Result<ExitStatus>>,
    drained: Drained,
) -> Option<&'static str> {
    if reaped.is_none() {
        Some("process could not be stopped")
    } else if execution.is_err() {
        Some("process execution or capture failed")
    } else if stopped.is_err() {
        Some("process group cleanup failed")
    } else if reaped.is_some_and(Result::is_err) {
        Some("process reaping failed")
    } else if drained == Drained::Failed {
        Some("process output drain failed")
    } else {
        None
    }
}

/// Publish the final status of a stopped job; any error makes it `failed`.
async fn publish(
    entry: &Entry,
    end: ProcessEnd,
    reaped: Option<std::io::Result<ExitStatus>>,
    drained: Drained,
    error: Option<&str>,
) {
    let status = reaped.and_then(Result::ok);
    let mut record = entry.record.lock().await;
    let _ = entry.finished.set(entry.started.elapsed());
    record.status.state = ProcessState::Finished;
    record.status.end = Some(if error.is_some() {
        ProcessEnd::Failed
    } else {
        end
    });
    record.status.exit_code = status.and_then(|status| status.code());
    record.status.signal = status.and_then(|status| status.signal());
    record.status.output_complete =
        drained == Drained::Complete && record.stdout.eof && record.stderr.eof;
    record.status.stdin_closed = true;
    record.status.error = error.map(str::to_owned);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::process::{Signal, kill_process_group};

    #[tokio::test]
    async fn refused_stop_finishes_the_job_as_failed() {
        let root = tempfile::tempdir().unwrap();
        let env = CommandEnv::default();
        let mut spawned = launch("sleep 30", root.path(), &env, Stdio::piped()).unwrap();
        let pid = spawned.group.pid().unwrap();
        // A shell under other credentials refuses every signal.
        spawned.group.refuse_all();
        let status = crate::persistent::initial_status("p1".into(), ".".into(), 60_000);
        let host = Host {
            limits: ProcessLimits::default(),
            outputs: None,
            ends: &Arc::new(crate::ends::Ends::new()),
            stop: CancellationToken::new(),
            detach: CancellationToken::new(),
            kept: None,
        };
        let (entry, _) = adopt(spawned, (Some("a"), "sleep 30"), status, host);
        entry.stop.cancel();
        let mut done = entry.done.clone();
        let finished =
            tokio::time::timeout(Duration::from_secs(5), done.wait_for(|done| *done)).await;
        let _killed = kill_process_group(pid, Signal::KILL);
        assert!(
            finished.is_ok(),
            "a shell refusing SIGKILL kept the job running"
        );
        let status = entry.record.lock().await.status();
        assert_eq!(status.state, ProcessState::Finished);
        assert_eq!(status.end, Some(ProcessEnd::Failed));
        assert_eq!(
            status.error.as_deref(),
            Some("process could not be stopped")
        );
        assert_eq!((status.exit_code, status.signal), (None, None));
    }
}
