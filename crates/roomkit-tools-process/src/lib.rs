//! Independent shell and persistent processes with bounded output and owned cleanup.
//!
//! [`ShellTool`] runs trusted commands with the host process's permissions.
//! A checked working directory is not a filesystem or network sandbox. Commands
//! receive only the environment the host selects with [`CommandEnv`]. On Unix
//! each command leads a new session, without a controlling terminal, and its
//! process group is stopped on cleanup. On Windows each command runs in the
//! `sh` of Git for Windows, without a window, and its job object is stopped
//! on cleanup. No RoomKit or Python is required.

// The crate's only unsafe code is the `setsid` call between fork and exec in
// `unix`, allowed on that one function, and the job objects of `win32`. Every
// other module forbids it.
#![deny(unsafe_code)]

#[forbid(unsafe_code)]
mod capture;
#[forbid(unsafe_code)]
mod ends;
#[forbid(unsafe_code)]
mod env;
#[forbid(unsafe_code)]
mod foreground;
#[forbid(unsafe_code)]
mod job;
#[forbid(unsafe_code)]
mod journal;
#[forbid(unsafe_code)]
mod output;
#[forbid(unsafe_code)]
mod persistent;
#[forbid(unsafe_code)]
mod process_types;
#[forbid(unsafe_code)]
mod shell;
#[forbid(unsafe_code)]
mod shell_handover;
#[forbid(unsafe_code)]
mod shell_jobs;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
#[forbid(unsafe_code)]
mod win;
#[cfg(windows)]
mod win32;

#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use win as platform;

pub use capture::CapturedOutput;
pub use ends::{JobEnd, JobEnds, JobTool};
pub use env::{CommandEnv, DEFAULT_INHERITED_ENV};
pub use output::{
    OutputArchive, OutputForgetInput, OutputForgetResult, OutputLimits, OutputPage,
    OutputReadInput, OutputStore,
};
pub use persistent::{ObservedProcess, ProcessSession};
pub use process_types::*;
pub use shell::{ShellInput, ShellLimits, ShellResult, ShellTool};

/// A working directory below `root` as the model sees it: relative to the
/// workspace, `.` for the root. A directory outside the root is refused,
/// never shown as the host's path.
fn relative_cwd(
    root: &std::path::Path,
    cwd: &std::path::Path,
) -> Result<String, roomkit_tools_core::ToolError> {
    let relative = cwd.strip_prefix(root).map_err(|_| {
        roomkit_tools_core::ToolError::AccessRefused("working directory is outside the root".into())
    })?;
    let relative = relative.to_string_lossy();
    Ok(if relative.is_empty() {
        ".".into()
    } else {
        relative.replace(std::path::MAIN_SEPARATOR, "/")
    })
}

/// The workspace rules for `root`, canonical, and the host's spelling of it,
/// `given`: as the filesystem tools hold them.
fn workspace(root: &std::path::Path, given: &std::path::Path) -> roomkit_tools_core::WorkspaceRoot {
    let given = std::path::absolute(given).unwrap_or_else(|_| root.to_path_buf());
    roomkit_tools_core::WorkspaceRoot::new(root.to_path_buf(), &given)
}

/// The working directory a call names, resolved as every workspace path is:
/// refused when it leaves the root, lexically or through a symbolic link,
/// named when it does not exist, I/O with `operation` otherwise. None or an
/// empty name is the root, as models send `""` for an optional field.
async fn working_directory(
    workspace: &roomkit_tools_core::WorkspaceRoot,
    requested: Option<&str>,
    operation: &'static str,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<std::path::PathBuf, roomkit_tools_core::ToolError> {
    let named = requested.filter(|name| !name.is_empty()).unwrap_or(".");
    let joined = workspace.join(named)?;
    let workspace = workspace.clone();
    let resolving = tokio::task::spawn_blocking(move || {
        workspace.resolve(&joined, operation, |path| std::fs::canonicalize(path))
    });
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(roomkit_tools_core::ToolError::Cancelled),
        resolved = resolving => resolved.map_err(|source| roomkit_tools_core::ToolError::Io {
            operation,
            source: std::io::Error::other(source),
        })?,
    }
}

/// Refuse a command above the host's `max` bytes with its size, that limit
/// and what to do instead.
fn check_command_size(command: &str, max: usize) -> Result<(), roomkit_tools_core::ToolError> {
    if command.len() > max {
        return Err(roomkit_tools_core::ToolError::LimitExceeded(format!(
            "command is {} bytes, over the host limit of {max}: write the script to a file, \
             then run it",
            command.len()
        )));
    }
    Ok(())
}

/// The runtime a call asks for, or the host default. A request above the
/// host maximum is refused with that maximum, so the model can correct it.
fn requested_timeout(
    requested: Option<std::num::NonZeroU64>,
    default_ms: u64,
    max_ms: u64,
) -> Result<u64, roomkit_tools_core::ToolError> {
    let timeout_ms = requested.map_or(default_ms, std::num::NonZeroU64::get);
    if timeout_ms > max_ms {
        return Err(roomkit_tools_core::ToolError::InvalidInput(format!(
            "timeout_ms exceeds the host maximum of {max_ms} ms"
        )));
    }
    Ok(timeout_ms)
}

#[cfg(test)]
mod relative_cwd_tests {
    use std::path::Path;

    #[test]
    fn a_directory_outside_the_root_is_refused_never_shown() {
        let root = Path::new("/srv/workspace");
        assert_eq!(super::relative_cwd(root, root).unwrap(), ".");
        assert_eq!(
            super::relative_cwd(root, &root.join("src/bin")).unwrap(),
            "src/bin"
        );
        assert!(matches!(
            super::relative_cwd(root, Path::new("/home/someone/project")),
            Err(roomkit_tools_core::ToolError::AccessRefused(_))
        ));
    }
}

// The README's example is compiled and run as a doctest.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
