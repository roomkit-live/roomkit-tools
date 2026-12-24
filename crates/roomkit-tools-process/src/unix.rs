//! Commands on Unix: `/bin/sh`, sessions and process groups.

use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use roomkit_tools_core::ToolError;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

use crate::CommandEnv;
use crate::job::Spawned;

/// The most bytes given to a command's stdin at once: the pipe takes what it
/// has room for.
pub(crate) const MAX_WRITE: usize = usize::MAX;

pub(crate) type Stdin = ChildStdin;
pub(crate) type Stdout = ChildStdout;
pub(crate) type Stderr = ChildStderr;

/// The exit code of a command, or the signal that ended it.
pub(crate) fn exit(status: ExitStatus) -> (Option<i32>, Option<i32>) {
    (status.code(), status.signal())
}

/// Start `command` in `cwd` with `env`, as [`spawn`] does, its output piped
/// and its stdin piped or closed.
pub(crate) fn launch(
    command: &str,
    (cwd, env): (&Path, &CommandEnv),
    piped_stdin: bool,
    kill_on_drop: bool,
    operation: &'static str,
) -> Result<Spawned, ToolError> {
    let stdin = if piped_stdin {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    let mut shell = shell_command(command, cwd, env, stdin);
    shell.kill_on_drop(kill_on_drop);
    let (mut child, group) = spawn(shell, operation)?;
    let missing = || ToolError::Io {
        operation: "open command pipe",
        source: std::io::Error::other("missing pipe"),
    };
    let stdout = child.stdout.take().ok_or_else(missing)?;
    let stderr = child.stderr.take().ok_or_else(missing)?;
    Ok(Spawned {
        stdin: child.stdin.take(),
        child,
        group,
        stdout,
        stderr,
        started: Instant::now(),
    })
}

/// `/bin/sh -c command` started in `cwd` with the host-selected environment,
/// and with piped stdout and stderr.
fn shell_command(command: &str, cwd: &Path, env: &CommandEnv, stdin: Stdio) -> Command {
    let mut shell = Command::new("/bin/sh");
    env.apply(&mut shell);
    shell
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    shell
}

/// Spawn `command` as the leader of a new session and of its process group.
///
/// The new session has no controlling terminal: a command that opens
/// `/dev/tty` fails instead of writing into the host's terminal or being
/// stopped by its job control. The group id is the child's pid.
fn spawn(mut command: Command, operation: &'static str) -> Result<(Child, Group), ToolError> {
    new_session(&mut command);
    let child = command
        .spawn()
        .map_err(|source| ToolError::Io { operation, source })?;
    // The group is exactly the positive child PID, never 0 or -1.
    let pid = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .filter(|id| *id > 1)
        .and_then(Pid::from_raw)
        .ok_or_else(|| ToolError::Io {
            operation: "identify process group",
            source: std::io::Error::other("missing child PID"),
        })?;
    Ok((child, Group::new(pid)))
}

#[expect(
    unsafe_code,
    reason = "setsid must run in the child between fork and exec"
)]
fn new_session(command: &mut Command) {
    // SAFETY: the closure runs in the forked child before exec. It captures
    // nothing, allocates nothing, takes no lock and only calls setsid, which
    // is async-signal-safe; an errno converts to an I/O error without allocating.
    unsafe {
        command.pre_exec(|| rustix::process::setsid().map(drop).map_err(Into::into));
    }
}

/// How long a shell that refused SIGKILL is awaited before it is left running.
const REAP_GRACE: Duration = Duration::from_millis(250);

type Kill = fn(Pid, Signal) -> rustix::io::Result<()>;
type KillShell = fn(&mut Child) -> std::io::Result<()>;

/// A spawned command's process group, stopped on drop.
pub(crate) struct Group {
    pid: Option<Pid>,
    kill: Kill,
    /// SIGKILL to the shell alone; tokio's, which never signals a reaped PID.
    kill_shell: KillShell,
}

impl Group {
    fn new(pid: Pid) -> Self {
        Self {
            pid: Some(pid),
            kill: kill_process_group,
            kill_shell: Child::start_kill,
        }
    }

    /// Observe exit while the kernel still holds the leader PID for this
    /// child. The subsequent group cleanup can safely use that identity.
    pub(crate) async fn wait_exit(&mut self, child: &mut Child) -> std::io::Result<()> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let pid = child
                .id()
                .and_then(|id| i32::try_from(id).ok())
                .and_then(Pid::from_raw)
                .ok_or_else(|| std::io::Error::other("missing child PID"))?;
            loop {
                match observed_exit(pid) {
                    Ok(true) => return Ok(()),
                    Ok(false) | Err(rustix::io::Errno::INTR) => {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    Err(error) => {
                        if error == rustix::io::Errno::CHILD {
                            self.release();
                        }
                        return Err(error.into());
                    }
                }
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        child.wait().await.map(drop)
    }

    pub(crate) async fn stop_and_reap(
        &mut self,
        child: &mut Child,
    ) -> (std::io::Result<()>, Option<std::io::Result<ExitStatus>>) {
        let stopped = self.stop();
        // Disarm Drop before wait can reap the child, including on errors or
        // cancellation. A numeric PGID is no longer ours after the reap.
        #[cfg(not(target_os = "macos"))]
        self.release();
        #[cfg(target_os = "macos")]
        let verify = self.pid.take().filter(|&pid| {
            stopped
                .as_ref()
                .is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
                && observed_exit(pid) == Ok(true)
        });
        let reaped = self.reap_shell(child).await;
        #[cfg(target_os = "macos")]
        if let Some(pid) = verify
            && reaped.as_ref().is_some_and(Result::is_ok)
            && group_disappeared(pid).await
        {
            return (Ok(()), reaped);
        }
        (stopped, reaped)
    }

    /// Send SIGKILL to the shell, if still running, and reap it.
    ///
    /// A shell that refuses the signal, such as one replaced by `sudo` and
    /// running under other credentials, is awaited [`REAP_GRACE`] at most:
    /// `None` then means it runs on outside cleanup, and the runtime reaps it
    /// whenever it exits.
    async fn reap_shell(&self, child: &mut Child) -> Option<std::io::Result<ExitStatus>> {
        let refused = (self.kill_shell)(child)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied);
        if refused {
            tokio::time::timeout(REAP_GRACE, child.wait()).await.ok()
        } else {
            Some(child.wait().await)
        }
    }

    /// Leave every member running: the group is no longer stopped, by
    /// [`Self::stop`] or on drop. Returns it, unless already stopped.
    pub(crate) fn release(&mut self) -> Option<Jobs> {
        self.pid.take().map(Jobs)
    }

    /// Send SIGKILL to every member at once; there is no graceful phase.
    fn stop(&mut self) -> std::io::Result<()> {
        if let Some(pid) = self.pid {
            match (self.kill)(pid, Signal::KILL) {
                Ok(()) | Err(rustix::io::Errno::SRCH) => self.pid = None,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn observed_exit(pid: Pid) -> rustix::io::Result<bool> {
    use rustix::process::{WaitId, WaitIdOptions, waitid};
    waitid(
        WaitId::Pid(pid),
        WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
    )
    .map(|status| status.is_some())
}

#[cfg(target_os = "macos")]
async fn group_disappeared(pid: Pid) -> bool {
    // XNU can return EPERM when the only member is a zombie. After reaping
    // the leader, only ESRCH clears that error. Probe without sending a signal.
    let deadline = tokio::time::Instant::now() + REAP_GRACE;
    loop {
        if test_kill_process_group(pid) == Err(rustix::io::Errno::SRCH) {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        drop(self.stop());
    }
}

/// The process group a command left running once its shell exited.
pub(crate) struct Jobs(Pid);

impl Jobs {
    /// Whether the group has a member left. One the host may not signal
    /// still runs.
    pub(crate) fn running(&self) -> bool {
        !matches!(
            test_kill_process_group(self.0),
            Err(rustix::io::Errno::SRCH)
        )
    }

    /// Send SIGKILL to every member the host may signal.
    pub(crate) fn stop(&self) {
        let _ = kill_process_group(self.0, Signal::KILL);
    }
}

/// Hand the pipes of a command whose jobs run on to drainers that outlive the
/// host. Dropping them instead would make a job's next write fail (EPIPE) or
/// kill it (SIGPIPE): a server logging each request would die or fail it.
pub(crate) fn hand_off(stdout: ChildStdout, stderr: ChildStderr) {
    for pipe in [stdout.into_owned_fd(), stderr.into_owned_fd()]
        .into_iter()
        .flatten()
    {
        drain_away(pipe);
    }
}

/// Read `pipe` until every writer closes it, from a shell in a session of its
/// own that outlives the host, discarding what it reads: with `cat` from the
/// host's `PATH`, or the shell's own `read` where there is none. Best effort:
/// a drainer that cannot start leaves the pipe to close.
fn drain_away(pipe: std::os::fd::OwnedFd) {
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    let mut command = Command::new("/bin/sh");
    command
        .args([
            "-c",
            "command -v cat > /dev/null 2>&1 && exec cat > /dev/null; while IFS= read -r _ || [ -n \"$_\" ]; do :; done",
        ])
        .env_clear()
        .env("PATH", path)
        .stdin(Stdio::from(pipe))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(false);
    if let Ok((child, mut group)) = spawn(command, "spawn output drainer") {
        group.release();
        // Without kill_on_drop, the runtime reaps it whenever it ends.
        drop(child);
    }
}

#[cfg(test)]
impl Group {
    /// The group id, for a test that stops the command itself.
    pub(crate) fn pid(&self) -> Option<Pid> {
        self.pid
    }

    /// Refuse every signal, to the group and to the shell, as members running
    /// under other credentials do. The test stops the command itself.
    pub(crate) fn refuse_all(&mut self) {
        self.kill = tests::refuse;
        self.kill_shell = |_| Err(std::io::ErrorKind::PermissionDenied.into());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use roomkit_tools_core::Output;
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::foreground::{Foreground, supervise};
    use crate::{ShellLimits, ShellResult};

    pub(super) fn refuse(_: Pid, _: Signal) -> rustix::io::Result<()> {
        Err(rustix::io::Errno::PERM)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn a_normal_exit_is_still_owned_while_stopping_and_never_signalled_after_reap() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 7"]);
        let (mut child, mut group) = spawn(command, "start test shell").unwrap();
        group.wait_exit(&mut child).await.unwrap();
        assert_eq!(observed_exit(group.pid().unwrap()), Ok(true));
        group.kill = refuse;
        let (stopped, reaped) = group.stop_and_reap(&mut child).await;
        #[cfg(target_os = "macos")]
        assert!(stopped.is_ok());
        #[cfg(target_os = "linux")]
        assert_eq!(
            stopped.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(reaped.unwrap().unwrap().code(), Some(7));
        group.kill = |_, _| panic!("signalled a group after reaping its leader");
        drop(group);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn an_exited_leader_cannot_mask_a_permission_error_for_remaining_members() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 2 >/dev/null 2>&1 & exit 0"]);
        let (mut child, mut group) = spawn(command, "start test shell").unwrap();
        group.wait_exit(&mut child).await.unwrap();
        group.kill = refuse;
        let (stopped, reaped) = group.stop_and_reap(&mut child).await;
        assert_eq!(reaped.unwrap().unwrap().code(), Some(0));
        assert_eq!(
            stopped.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }

    fn started(foreground: &Foreground) -> Spawned {
        launch(
            &foreground.command,
            (&foreground.cwd, &foreground.env),
            false,
            true,
            "spawn shell",
        )
        .unwrap()
    }

    #[tokio::test]
    async fn refused_group_signal_keeps_a_finished_command_result() {
        let root = tempfile::tempdir().unwrap();
        let foreground = Foreground {
            command: "printf done; printf warning >&2; exit 3".into(),
            cwd: root.path().to_owned(),
            shown_cwd: ".".into(),
            env: Arc::default(),
            limits: ShellLimits::default(),
            timeout_ms: 10_000,
            capped_from: None,
            outputs: None,
            owner: None,
            jobs: Arc::default(),
            started: Instant::now(),
            processes: None,
        };
        let mut command = started(&foreground);
        // A member running under other credentials refuses the group signal.
        command.group.kill = refuse;
        let result = supervise(command, foreground, &CancellationToken::new())
            .await
            .unwrap()
            .data;
        assert_eq!(result.exit_code, Some(3));
        assert_eq!(result.stdout.text, "done");
        assert_eq!(result.stderr.text, "warning");
        assert!(result.output_complete);
    }

    /// Supervise `command` while every signal is refused, as for a shell
    /// running under other credentials, then stop it for real.
    async fn supervise_refused(
        command: &str,
        timeout_ms: u64,
        cancel: &CancellationToken,
    ) -> Result<Output<ShellResult>, ToolError> {
        let root = tempfile::tempdir().unwrap();
        let foreground = Foreground {
            command: command.into(),
            cwd: root.path().to_owned(),
            shown_cwd: ".".into(),
            env: Arc::default(),
            limits: ShellLimits::default(),
            timeout_ms,
            capped_from: None,
            outputs: None,
            owner: None,
            jobs: Arc::default(),
            started: Instant::now(),
            processes: None,
        };
        let mut command = started(&foreground);
        let pid = command.group.pid.unwrap();
        command.group.refuse_all();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            supervise(command, foreground, cancel),
        )
        .await;
        let _killed = kill_process_group(pid, Signal::KILL);
        result.expect("a shell refusing SIGKILL held the call")
    }

    #[tokio::test]
    async fn refused_shell_signal_still_returns_the_timeout() {
        let result = supervise_refused("sleep 30", 100, &CancellationToken::new())
            .await
            .unwrap()
            .data;
        assert!(result.timed_out);
        // No status: the shell could not be stopped and runs on outside cleanup.
        assert_eq!((result.exit_code, result.signal), (None, None));
        assert!(!result.output_complete);
    }

    #[tokio::test]
    async fn refused_shell_signal_still_returns_the_cancellation() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let result = supervise_refused("sleep 30", 10_000, &cancel).await;
        assert!(matches!(result, Err(ToolError::Cancelled)), "{result:?}");
    }
}
