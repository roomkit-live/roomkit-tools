//! Commands on Windows: the `sh` of Git for Windows, and job objects.

use std::ffi::OsString;
use std::fs::File;
use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::os::windows::io::{AsHandle as _, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::pin::{Pin, pin};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use roomkit_tools_core::ToolError;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::process::{Child, Command};

use crate::CommandEnv;
use crate::job::Spawned;
use crate::win32::{Job, STOPPED, resume};

/// `CREATE_NO_WINDOW`: a console of its own, never shown. The command does
/// not write into the host's.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// `CREATE_SUSPENDED`: nothing runs before the command is in its job.
const CREATE_SUSPENDED: u32 = 0x0000_0004;

/// How the shell receives the command. On its command line, the shells of
/// Git, MSYS2 and Cygwin would expand it as they expand a typed line.
const COMMAND_VARIABLE: &str = "ROOMKIT_TOOLS_COMMAND";
const RUN_COMMAND: &str = "__roomkit_command=$ROOMKIT_TOOLS_COMMAND; \
     unset ROOMKIT_TOOLS_COMMAND; eval \"$__roomkit_command\"";
/// The longest environment value Windows takes is 32,767 units, name included.
const MAX_COMMAND_UNITS: usize = 32_000;

/// How long a shell that could not be stopped is awaited.
const REAP_GRACE: Duration = Duration::from_millis(250);

/// The most bytes given to a command's stdin at once. A write is taken whole,
/// then waits for the command to read what the pipe has no room for.
pub(crate) const MAX_WRITE: usize = 4096;

pub(crate) type Stdin = NamedPipeServer;
pub(crate) type Stdout = Pipe;
pub(crate) type Stderr = Pipe;

/// The exit code of a command, `None` when it was stopped: Windows has no
/// signals.
pub(crate) fn exit(status: ExitStatus) -> (Option<i32>, Option<i32>) {
    let code = status.code().filter(|code| code.cast_unsigned() != STOPPED);
    (code, None)
}

/// Start `command` in `cwd` with `env`, in a job object of its own, its
/// output piped and its stdin piped or closed.
pub(crate) fn launch(
    command: &str,
    (cwd, env): (&Path, &CommandEnv),
    piped_stdin: bool,
    kill_on_drop: bool,
    operation: &'static str,
) -> Result<Spawned, ToolError> {
    let io = |source| ToolError::Io { operation, source };
    let units = command.encode_utf16().count();
    if units > MAX_COMMAND_UNITS {
        return Err(ToolError::LimitExceeded(format!(
            "command is {units} characters, over the {MAX_COMMAND_UNITS} that Windows takes: \
             write the script to a file, then run it"
        )));
    }
    let (stdin, stdin_end) = if piped_stdin {
        let (host, command) = pipe(Way::In).map_err(io)?;
        (Some(host), Stdio::from(command))
    } else {
        (None, Stdio::null())
    };
    let (stdout, stdout_end) = pipe(Way::Out).map_err(io)?;
    let (stderr, stderr_end) = pipe(Way::Out).map_err(io)?;
    let mut shell = Command::new(shell()?);
    env.apply(&mut shell);
    shell
        .args(["-c", RUN_COMMAND])
        .env(COMMAND_VARIABLE, command)
        .current_dir(plain(cwd))
        .stdin(stdin_end)
        .stdout(stdout_end)
        .stderr(stderr_end)
        .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
        .kill_on_drop(kill_on_drop);
    let job = Job::new().map_err(io)?;
    let mut child = shell.spawn().map_err(io)?;
    if let Err(source) = enter(&job, &child) {
        // It may be outside the job, and never ran.
        drop(child.start_kill());
        return Err(io(source));
    }
    Ok(Spawned {
        child,
        group: Group { job: Some(job) },
        stdin,
        stdout: Pipe(stdout),
        stderr: Pipe(stderr),
        started: Instant::now(),
    })
}

/// Put the suspended `child` in `job`, then let it run.
fn enter(job: &Job, child: &Child) -> std::io::Result<()> {
    let (Some(handle), Some(id)) = (child.raw_handle(), child.id()) else {
        return Err(std::io::Error::other("missing child handle"));
    };
    job.assign(handle)?;
    resume(id)
}

/// The shell commands run in: that of Git for Windows, found from the `git`
/// of the host's `PATH` or where its installers put it, or else an `sh` of
/// that `PATH`.
fn shell() -> Result<PathBuf, ToolError> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    find_shell(&path, |name| std::env::var_os(name)).ok_or_else(|| {
        ToolError::UnsupportedResource(
            "commands need the sh of Git for Windows, which is not installed: \
             https://git-scm.com/download/win"
                .into(),
        )
    })
}

/// Where Git for Windows installs itself: for every user, for one, with Scoop.
const INSTALLED: [(&str, &str); 5] = [
    ("ProgramFiles", "Git"),
    ("ProgramW6432", "Git"),
    ("ProgramFiles(x86)", "Git"),
    ("LOCALAPPDATA", r"Programs\Git"),
    ("USERPROFILE", r"scoop\apps\git\current"),
];

fn find_shell(
    path: &std::ffi::OsStr,
    variable: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    // A relative entry would name a folder of the workspace.
    let folders: Vec<PathBuf> = std::env::split_paths(path)
        .filter(|folder| folder.is_absolute())
        .collect();
    // Git's own `git` is in `cmd`, `bin` or `mingw64\bin`.
    let beside_git = folders
        .iter()
        .filter(|folder| folder.join("git.exe").is_file())
        .flat_map(|folder| folder.ancestors().skip(1).take(2))
        .map(Path::to_path_buf);
    let installed = INSTALLED
        .iter()
        .filter_map(|(name, folder)| Some(PathBuf::from(variable(name)?).join(folder)));
    // `bin\sh.exe` gives the command Git's own `PATH`; `usr\bin\sh.exe` would not.
    beside_git
        .chain(installed)
        .map(|root| root.join(r"bin\sh.exe"))
        .chain(folders.iter().map(|folder| folder.join("sh.exe")))
        .find(|shell| shell.is_file())
}

/// `path` without the `\\?\` that canonical paths start with, which many
/// programs refuse as a working directory.
fn plain(path: &Path) -> PathBuf {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return path.to_path_buf();
    };
    let root = match prefix.kind() {
        Prefix::VerbatimDisk(disk) => format!(r"{}:\", char::from(disk)).into(),
        Prefix::VerbatimUNC(server, share) => {
            let mut root = OsString::from(r"\\");
            root.push(server);
            root.push(r"\");
            root.push(share);
            root.push(r"\");
            root
        }
        Prefix::Verbatim(_) | Prefix::DeviceNS(_) | Prefix::UNC(..) | Prefix::Disk(_) => {
            return path.to_path_buf();
        }
    };
    let rest = parts.filter(|part| !matches!(part, Component::RootDir));
    std::iter::once(Component::Normal(&root))
        .chain(rest)
        .collect()
}

/// A command's job object, stopped on drop.
pub(crate) struct Group {
    job: Option<Job>,
}

impl Group {
    /// Wait for the shell to exit. Its handle keeps its identity afterwards.
    pub(crate) async fn wait_exit(&mut self, child: &mut Child) -> std::io::Result<()> {
        child.wait().await.map(drop)
    }

    /// Stop every process of the job, then reap the shell. `None`: it could
    /// not be stopped, and runs on outside cleanup.
    pub(crate) async fn stop_and_reap(
        &mut self,
        child: &mut Child,
    ) -> (std::io::Result<()>, Option<std::io::Result<ExitStatus>>) {
        let stopped = self.stop();
        let refused = stopped.is_err() && child.start_kill().is_err();
        let reaped = if refused {
            tokio::time::timeout(REAP_GRACE, child.wait()).await.ok()
        } else {
            Some(child.wait().await)
        };
        (stopped, reaped)
    }

    /// Leave every process running: the job is no longer stopped, by
    /// [`Self::stop`] or on drop. Returns it, unless already stopped.
    pub(crate) fn release(&mut self) -> Option<Jobs> {
        let job = self.job.take()?;
        // Refused only for a job that is not ours: closing it then stops it.
        drop(job.arm(false));
        Some(Jobs(job))
    }

    /// Stop every process of the job at once; there is no graceful phase.
    fn stop(&mut self) -> std::io::Result<()> {
        if let Some(job) = &self.job {
            job.stop()?;
            self.job = None;
        }
        Ok(())
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        drop(self.stop());
    }
}

/// The job object of the processes a command left running once its shell
/// exited.
pub(crate) struct Jobs(Job);

impl Jobs {
    pub(crate) fn running(&self) -> bool {
        self.0.running()
    }

    pub(crate) fn stop(&self) {
        drop(self.0.stop());
    }
}

/// The host's end of a command's output. Unlike tokio's own, whose reads each
/// hold a thread until the command writes, its reads can be cancelled: a job
/// left running does not keep the host from exiting. Nor does its stdin.
pub(crate) struct Pipe(NamedPipeServer);

impl AsyncRead for Pipe {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match Pin::new(&mut self.0).poll_read(context, buffer) {
            // Every writer closed its end.
            Poll::Ready(Err(error)) if error.kind() == std::io::ErrorKind::BrokenPipe => {
                Poll::Ready(Ok(()))
            }
            read @ (Poll::Ready(_) | Poll::Pending) => read,
        }
    }
}

/// Which way a pipe goes, as the command sees it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    In,
    Out,
}

/// How many bytes a pipe holds, as on Linux.
const PIPE_BYTES: u32 = 64 * 1024;

/// A new pipe: the host's end, and the command's.
fn pipe(way: Way) -> std::io::Result<(NamedPipeServer, File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = format!(
        r"\\.\pipe\roomkit-tools-{}-{}-{:016x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
        // Unguessable, so that no other program can take the name first.
        RandomState::new().build_hasher().finish(),
    );
    let host = ServerOptions::new()
        .access_inbound(way == Way::Out)
        .access_outbound(way == Way::In)
        .in_buffer_size(PIPE_BYTES)
        .out_buffer_size(PIPE_BYTES)
        .first_pipe_instance(true)
        .max_instances(1)
        .create(&name)?;
    let command = File::options()
        .read(way == Way::In)
        .write(way == Way::Out)
        .open(&name)?;
    // The other end is open: this returns at once.
    let connected = pin!(host.connect()).poll(&mut Context::from_waker(Waker::noop()));
    match connected {
        Poll::Ready(connected) => connected?,
        Poll::Pending => return Err(std::io::Error::other("the pipe did not connect")),
    }
    Ok((host, command))
}

/// Hand the pipes of a command whose jobs run on to drainers that outlive the
/// host. Closing them instead would make a job's next write fail: a server
/// logging each request would die or fail it.
pub(crate) fn hand_off(stdout: Stdout, stderr: Stderr) {
    for pipe in [stdout, stderr] {
        let handle = pipe.0.as_handle().try_clone_to_owned();
        // Its pending read is cancelled first.
        drop(pipe);
        if let Ok(handle) = handle {
            drain_away(handle);
        }
    }
}

/// Read `pipe` until every writer closes it, from a process outside every job
/// of this crate, discarding what it reads. Best effort: a drainer that
/// cannot start leaves the pipe to close.
fn drain_away(pipe: OwnedHandle) {
    let Ok(shell) = shell() else { return };
    let mut command = Command::new(shell);
    CommandEnv::default().apply(&mut command);
    command
        .args(["-c", "exec cat > /dev/null"])
        .stdin(Stdio::from(pipe))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(false);
    drop(command.spawn());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_paths_lose_their_prefix_and_others_stay() {
        for (canonical, shown) in [
            (r"\\?\C:\work\a b", r"C:\work\a b"),
            (r"\\?\C:\", r"C:\"),
            (r"\\?\UNC\server\share\work", r"\\server\share\work"),
            (r"C:\work", r"C:\work"),
            (r"\\server\share\work", r"\\server\share\work"),
        ] {
            assert_eq!(plain(Path::new(canonical)).as_os_str(), shown);
        }
    }

    #[test]
    fn git_is_found_from_its_path_then_where_it_installs_then_any_sh() {
        let root = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            let path = root.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            path
        };
        let other = file(r"msys\sh.exe");
        file(r"chosen\cmd\git.exe");
        let chosen = file(r"chosen\bin\sh.exe");
        let programs = root.path().join("programs");
        let installed = file(r"programs\Git\bin\sh.exe");
        let path = |folders: &[&str]| {
            let folders = folders.iter().map(|folder| root.path().join(folder));
            std::env::join_paths(folders).unwrap()
        };
        let programs = |name: &str| (name == "ProgramFiles").then(|| programs.clone().into());
        let found = find_shell(&path(&["msys", r"chosen\cmd"]), programs);
        assert_eq!(found, Some(chosen));
        assert_eq!(find_shell(&path(&["msys"]), programs), Some(installed));
        assert_eq!(find_shell(&path(&["msys"]), |_| None), Some(other));
        assert_eq!(find_shell(&path(&["chosen"]), |_| None), None);
        // A folder of the workspace is never searched.
        assert_eq!(find_shell("msys".as_ref(), |_| None), None);
    }
}
