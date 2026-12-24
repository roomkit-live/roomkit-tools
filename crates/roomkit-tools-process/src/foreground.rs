//! The foreground `shell` command: captured until it exits, times out or is
//! cancelled, then cleaned up, or moved to the background at its timeout.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::Arc;
use std::time::Duration;

use roomkit_tools_core::{Output, ToolError};
use tokio::process::Child;
use tokio_util::sync::CancellationToken;

use crate::capture::Capture;
use crate::job::Spawned;
use crate::platform::{Group, Jobs, Stderr, Stdout};
use crate::{CommandEnv, ShellLimits, ShellResult};

fn io(operation: &'static str, source: std::io::Error) -> ToolError {
    ToolError::Io { operation, source }
}

/// One foreground command and the host settings it runs with.
pub(crate) struct Foreground {
    pub(crate) command: String,
    pub(crate) cwd: PathBuf,
    /// The working directory relative to the workspace, as the result names it.
    pub(crate) shown_cwd: String,
    pub(crate) env: Arc<CommandEnv>,
    pub(crate) limits: ShellLimits,
    pub(crate) timeout_ms: u64,
    /// The `timeout_ms` the call asked for, when the host maximum capped it.
    pub(crate) capped_from: Option<u64>,
    /// The store and the archives' owner, `None` for the standalone one.
    pub(crate) outputs: Option<(crate::OutputStore, Option<String>)>,
    /// The caller's trusted owner, `None` for the standalone one.
    pub(crate) owner: Option<String>,
    /// Who follows the jobs the command leaves running.
    pub(crate) jobs: Arc<crate::shell_jobs::ShellJobs>,
    /// When the command started: its jobs' ends count from it.
    pub(crate) started: std::time::Instant,
    /// The session the command moves to at its timeout, if it moves.
    pub(crate) processes: Option<crate::ProcessSession>,
}

pub(crate) async fn run(
    foreground: Foreground,
    cancel: CancellationToken,
) -> Result<Output<ShellResult>, ToolError> {
    if cancel.is_cancelled() {
        return Err(ToolError::Cancelled);
    }
    // A command that may move to the background must outlive its handle once
    // its session lets it go; its group stops it on every other path.
    let command = crate::platform::launch(
        &foreground.command,
        (&foreground.cwd, &foreground.env),
        false,
        foreground.processes.is_none(),
        "spawn shell",
    )?;
    supervise(command, foreground, &cancel).await
}

/// How the wait for a foreground command ended.
enum Waited {
    /// The shell exited on its own.
    Exited,
    TimedOut,
    Cancelled,
}

/// Capture `command`'s output until it exits, times out or is cancelled. A
/// read cut short loses no byte: each one read is captured before the next
/// await, so capture can go on from the same pipes.
async fn wait(
    command: &mut Spawned,
    (out, err): (&mut Capture, &mut Capture),
    timeout_ms: u64,
    cancel: &CancellationToken,
) -> std::io::Result<Waited> {
    let Spawned {
        child,
        group,
        stdout,
        stderr,
        ..
    } = command;
    tokio::select! {
        biased;
        () = cancel.cancelled() => Ok(Waited::Cancelled),
        () = tokio::time::sleep(Duration::from_millis(timeout_ms)) => Ok(Waited::TimedOut),
        status = group.wait_exit(child) => status.map(|()| Waited::Exited),
        error = async {
            tokio::try_join!(out.drain(stdout), err.drain(stderr))?;
            // EOF is not process exit: a command can close both streams and run on.
            std::future::pending::<std::io::Result<Waited>>().await
        } => error,
    }
}

/// Capture a spawned command until it exits, times out or is cancelled, then
/// stop its group, reap it and drain what its pipes still hold. One still
/// running at its timeout moves to the background instead, when it may.
pub(crate) async fn supervise(
    mut command: Spawned,
    foreground: Foreground,
    cancel: &CancellationToken,
) -> Result<Output<ShellResult>, ToolError> {
    command.started = foreground.started;
    let mut out = Capture::new(foreground.limits.max_output_bytes);
    let mut err = Capture::new(foreground.limits.max_output_bytes);
    if let Some((store, owner)) = &foreground.outputs {
        out.archive(Some(store.begin(owner.as_deref())));
        err.archive(Some(store.begin(owner.as_deref())));
    }
    let captures = (&mut out, &mut err);
    let waited = wait(&mut command, captures, foreground.timeout_ms, cancel).await;
    let mut refused = None;
    if let (Ok(Waited::TimedOut), Some(processes)) = (&waited, &foreground.processes) {
        let captures = (&mut out, &mut err);
        match crate::shell_handover::take_over(processes, &foreground, command, captures, cancel)
            .await
        {
            Ok(status) => {
                return Ok(crate::shell_handover::moved((out, err), status, &foreground).await);
            }
            Err((error, back)) => {
                command = *back;
                refused = Some(error);
            }
        }
    }
    let result = stop(command, (out, err), waited, &foreground, cancel).await?;
    let notes = Notes {
        refused: refused.as_ref(),
        capped_from: foreground.capped_from,
        ..Notes::default()
    };
    Ok(render(result, &notes))
}

/// Stop the group of a command that ended its wait, unless it exited on its
/// own leaving jobs to keep, reap it and drain what its pipes still hold.
async fn stop(
    mut command: Spawned,
    (mut out, mut err): (Capture, Capture),
    waited: std::io::Result<Waited>,
    foreground: &Foreground,
    cancel: &CancellationToken,
) -> Result<ShellResult, ToolError> {
    let timed_out = matches!(waited, Ok(Waited::TimedOut));
    let cancelled = matches!(waited, Ok(Waited::Cancelled));
    // A shell that ended on its own may leave its background jobs running.
    let kept = foreground.limits.keep_background_jobs && matches!(waited, Ok(Waited::Exited));
    let mut status = if kept {
        None
    } else {
        stop_and_reap(&mut command.group, &mut command.child).await?
    };
    waited.map_err(|source| io("capture shell output", source))?;
    let (stdout, stderr) = (&mut command.stdout, &mut command.stderr);
    let output_complete = drain_rest(&mut out, &mut err, stdout, stderr).await?;
    tokio::join!(out.finish_archive(), err.finish_archive());
    // A cancelled call returns no result: its archives are all that is left.
    // Its kept jobs stop with it, the group not being released.
    if cancelled || cancel.is_cancelled() {
        return Err(ToolError::Cancelled);
    }
    if kept {
        let left = command.group.release();
        status = Some(
            command
                .child
                .wait()
                .await
                .map_err(|source| io("reap shell", source))?,
        );
        if let Some(left) = left {
            follow(foreground, left);
        }
        // A job still holding a pipe writes to a drainer from now on.
        if !output_complete {
            crate::platform::hand_off(command.stdout, command.stderr);
        }
    }
    if let Some((store, _)) = &foreground.outputs {
        out.discard_whole_archive(store);
        err.discard_whole_archive(store);
    }
    let (exit_code, signal) = status.map_or((None, None), crate::platform::exit);
    Ok(ShellResult {
        cwd: foreground.shown_cwd.clone(),
        exit_code,
        signal,
        timed_out,
        timeout_ms: foreground.timeout_ms,
        output_complete,
        stdout: out.finish(),
        stderr: err.finish(),
        process_id: None,
    })
}

/// Follow the group `left` that `foreground` left running, if any job is left
/// in it, so that its end is told.
fn follow(foreground: &Foreground, left: Jobs) {
    let end = crate::shell_jobs::left_running(
        foreground.owner.clone(),
        foreground.command.clone(),
        foreground.shown_cwd.clone(),
    );
    foreground.jobs.follow(left, end, foreground.started);
}

/// Stop the whole group, which also ends background jobs after a normal exit,
/// then stop and reap the shell.
///
/// The group signal fails only when no member can be signalled, such as
/// members left running under other credentials (`sudo -b`); those stay
/// outside cleanup. A shell that runs under other credentials itself cannot be
/// stopped either: past a short grace it is left running and `None` is
/// returned, so the call still ends with its timeout or cancellation.
async fn stop_and_reap(
    group: &mut Group,
    child: &mut Child,
) -> Result<Option<ExitStatus>, ToolError> {
    let (_, reaped) = group.stop_and_reap(child).await;
    reaped
        .transpose()
        .map_err(|source| io("reap shell", source))
}

/// Drain the bytes still in the pipes once the group is stopped. Escaped
/// children can keep inherited pipes open, so this waits at most 250 ms and
/// returns whether both pipes reached EOF.
async fn drain_rest(
    out: &mut Capture,
    err: &mut Capture,
    stdout: &mut Stdout,
    stderr: &mut Stderr,
) -> Result<bool, ToolError> {
    let drained = tokio::time::timeout(Duration::from_millis(250), async {
        tokio::try_join!(out.drain(stdout), err.drain(stderr))
    })
    .await;
    match drained {
        Ok(result) => result
            .map(|_| true)
            .map_err(|source| io("drain shell output", source)),
        Err(_) => Ok(false),
    }
}

/// What a shell result's text says besides its data.
#[derive(Default)]
pub(crate) struct Notes<'a> {
    /// Why the command was not moved to the background.
    pub(crate) refused: Option<&'a ToolError>,
    /// The `timeout_ms` the call asked for, when the host maximum capped it.
    pub(crate) capped_from: Option<u64>,
    /// The lifetime of the process the command moved to, from its start.
    pub(crate) lifetime_ms: Option<u64>,
}

/// The text of `data`, with what `notes` adds.
pub(crate) fn render(data: ShellResult, notes: &Notes<'_>) -> Output<ShellResult> {
    let mut text = head(&data, notes.lifetime_ms);
    text.push('\n');
    if let Some(asked) = notes.capped_from {
        let _written = writeln!(
            text,
            "timeout_ms {asked} capped to the host maximum of {} ms",
            data.timeout_ms
        );
    }
    if let Some(error) = notes.refused {
        let _written = writeln!(text, "not moved to the background: {error}");
    }
    // Before what the command wrote, which could imitate these lines.
    crate::output::append_metadata(
        &mut text,
        data.stdout.archive.as_ref(),
        data.stderr.archive.as_ref(),
    );
    crate::output::push_stream(&mut text, "stdout:", &data.stdout.text);
    crate::output::push_stream(&mut text, "stderr:", &data.stderr.text);
    Output::new(data, text)
}

/// The first line of `data`'s text: how the command ended, or where it
/// moved and how long it may run there.
fn head(data: &ShellResult, lifetime_ms: Option<u64>) -> String {
    let mut text = match &data.process_id {
        Some(_) => format!("still running after {} ms", data.timeout_ms),
        None => outcome(data),
    };
    if data.stdout.text.is_empty() && data.stderr.text.is_empty() {
        text.push_str(" (no output)");
    }
    if let Some(id) = &data.process_id {
        let _written = write!(text, ": moved to the background as {id}");
        if let Some(lifetime_ms) = lifetime_ms {
            let _written = write!(text, "; {}", crate::persistent::lifetime(lifetime_ms));
        }
        // Its process's offsets count from the move, not from the command's start.
        text.push_str(
            "; process_read reads what it writes after the move, each stream from offset 0",
        );
    }
    text
}

/// How a command ended, under the names of its result.
fn outcome(data: &ShellResult) -> String {
    let mut text = format!("exit_code={}", crate::output::nullable(data.exit_code));
    if let Some(signal) = data.signal {
        let _written = write!(text, ", signal={signal}");
    }
    if data.timed_out {
        text.push_str(", timed_out=true");
    }
    if !data.output_complete {
        text.push_str(", output_complete=false");
    }
    text
}
