//! Run the desktop's own helper programs under a deadline and a cancellation token.

use std::process::{ExitStatus, Stdio};
use std::time::Instant;

use roomkit_tools_core::ToolError;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

/// Bytes of a helper's error output kept for its message.
const STDERR_BYTES: usize = 8 * 1024;

/// How a helper's output is handled.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Capture {
    /// Read standard output up to this many bytes, and standard error.
    Output(usize),
    /// Read standard error only.
    Errors,
    /// Read nothing: the helper forks a process that keeps serving the clipboard
    /// and would hold a pipe open (xclip, wl-copy).
    Nothing,
    /// A launcher: read nothing, and leave it running at the deadline, since
    /// stopping it could stop the application it started.
    Launch,
}

/// One helper program call.
#[derive(Debug)]
pub(crate) struct Helper {
    program: &'static str,
    args: Vec<String>,
    stdin: Option<Vec<u8>>,
    env: Vec<(&'static str, &'static str)>,
    capture: Capture,
}

/// A finished helper. A launcher still running at the deadline has no status.
#[derive(Debug)]
pub(crate) struct Ran {
    pub status: Option<ExitStatus>,
    pub stdout: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr: String,
}

impl Ran {
    pub(crate) fn success(&self) -> bool {
        self.status.is_none_or(|status| status.success())
    }

    /// The last non-empty line of the helper's error output, shortened.
    pub(crate) fn reason(&self) -> String {
        let line = self
            .stderr
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .unwrap_or_default();
        line.chars().take(200).collect()
    }
}

impl Helper {
    pub(crate) fn new<I, S>(program: &'static str, args: I, capture: Capture) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            program,
            args: args.into_iter().map(Into::into).collect(),
            stdin: None,
            env: Vec::new(),
            capture,
        }
    }

    pub(crate) fn stdin(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(bytes.into());
        self
    }

    pub(crate) fn env(mut self, key: &'static str, value: &'static str) -> Self {
        self.env.push((key, value));
        self
    }

    /// Run to completion, the deadline or cancellation, whichever comes first.
    pub(crate) async fn run(
        self,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<Ran, ToolError> {
        let program = self.program;
        let launch = matches!(self.capture, Capture::Launch);
        let mut command = Command::new(program);
        command
            .args(&self.args)
            .envs(self.env.iter().copied())
            .stdin(if self.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(match self.capture {
                Capture::Output(_) => Stdio::piped(),
                Capture::Errors | Capture::Nothing | Capture::Launch => Stdio::null(),
            })
            .stderr(match self.capture {
                Capture::Output(_) | Capture::Errors => Stdio::piped(),
                Capture::Nothing | Capture::Launch => Stdio::null(),
            })
            .kill_on_drop(!launch);
        // A console program started by a windowed host opens a console window
        // of its own, over the person's work: the helpers run without one.
        #[cfg(windows)]
        command.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
        let mut child = command
            .spawn()
            .map_err(|error| spawn_error(program, error))?;
        let input = self.stdin;
        let mut stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let limit = match self.capture {
            Capture::Output(limit) => limit,
            Capture::Errors | Capture::Nothing | Capture::Launch => 0,
        };
        let work = async {
            if let (Some(pipe), Some(bytes)) = (stdin.as_mut(), input) {
                pipe.write_all(&bytes)
                    .await
                    .map_err(|source| io("write to a desktop helper program", source))?;
            }
            drop(stdin);
            let ((stdout, stdout_truncated), (stderr, _)) =
                tokio::join!(bounded(stdout, limit), bounded(stderr, STDERR_BYTES));
            if stdout_truncated {
                // Nothing more is read: a helper blocked writing the rest stops here.
                drop(child.start_kill());
            }
            let status = child
                .wait()
                .await
                .map_err(|source| io("wait for a desktop helper program", source))?;
            Ok::<_, ToolError>(Ran {
                status: Some(status),
                stdout,
                stdout_truncated,
                stderr: String::from_utf8_lossy(&stderr).into_owned(),
            })
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(ToolError::Cancelled),
            () = tokio::time::sleep_until(deadline.into()) => {
                if launch {
                    Ok(Ran { status: None, stdout: Vec::new(), stdout_truncated: false, stderr: String::new() })
                } else {
                    Err(ToolError::LimitExceeded(format!("{program} did not finish before the deadline")))
                }
            }
            ran = work => ran,
        }
    }
}

async fn bounded(pipe: Option<impl AsyncRead + Unpin>, limit: usize) -> (Vec<u8>, bool) {
    let mut bytes = Vec::new();
    let Some(pipe) = pipe else {
        return (bytes, false);
    };
    let take = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    // A read error ends the output; the exit status still reports the helper's result.
    drop(pipe.take(take).read_to_end(&mut bytes).await);
    let truncated = bytes.len() > limit;
    bytes.truncate(limit);
    (bytes, truncated)
}

fn io(operation: &'static str, source: std::io::Error) -> ToolError {
    ToolError::Io { operation, source }
}

fn spawn_error(program: &str, error: std::io::Error) -> ToolError {
    if error.kind() == std::io::ErrorKind::NotFound {
        ToolError::UnsupportedResource(missing_helper(program))
    } else {
        io("start a desktop helper program", error)
    }
}

/// Whether `program` is an executable file in a folder of `PATH`, found
/// without running it.
pub(crate) fn installed(program: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|folder| executable(&folder.join(program)))
}

fn executable(path: &std::path::Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

/// The message for a helper program that is not installed, naming its package on Linux.
pub(crate) fn missing_helper(program: &str) -> String {
    let package = match program {
        "xclip" => Some("xclip"),
        "xdotool" => Some("xdotool"),
        "xprop" => Some("x11-utils (xorg-xprop on Arch)"),
        "wl-copy" | "wl-paste" => Some("wl-clipboard"),
        "wtype" => Some("wtype"),
        "maim" => Some("maim"),
        "import" => Some("imagemagick"),
        "grim" => Some("grim"),
        "gtk-launch" => Some("libgtk-3-bin (gtk3 on Fedora and Arch)"),
        "gio" => Some("libglib2.0-bin (glib2 on Fedora and Arch)"),
        "xdg-open" => Some("xdg-utils"),
        "playerctl" => Some("playerctl"),
        "notify-send" => Some("libnotify-bin (libnotify on Fedora and Arch)"),
        "wpctl" => Some("wireplumber"),
        "pactl" => Some("pulseaudio-utils (libpulse on Fedora and Arch)"),
        "ffmpeg" => Some("ffmpeg"),
        _ => None,
    };
    match package {
        Some(package) => {
            format!("Missing helper program {program}: install the {package} package.")
        }
        None => format!("Missing helper program {program}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }

    #[tokio::test]
    async fn a_missing_program_names_its_package() {
        let error = Helper::new("roomkit-no-such-helper", ["x"], Capture::Errors)
            .run(soon(), &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(
            matches!(error, ToolError::UnsupportedResource(_)),
            "{error}"
        );
        assert_eq!(
            missing_helper("wl-copy"),
            "Missing helper program wl-copy: install the wl-clipboard package."
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn output_is_bounded_and_stdin_reaches_the_helper() {
        let ran = Helper::new("cat", Vec::<String>::new(), Capture::Output(4))
            .stdin("abcdefgh")
            .run(soon(), &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(ran.stdout, b"abcd");
        assert!(ran.stdout_truncated);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_deadline_stops_a_helper_but_not_a_launcher() {
        let late = Instant::now() + Duration::from_millis(100);
        let error = Helper::new("sleep", ["5"], Capture::Errors)
            .run(late, &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(error, ToolError::LimitExceeded(_)), "{error}");
        let late = Instant::now() + Duration::from_millis(100);
        let ran = Helper::new("sleep", ["1"], Capture::Launch)
            .run(late, &CancellationToken::new())
            .await
            .unwrap();
        assert!(ran.status.is_none() && ran.success());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_reason_is_the_last_error_line() {
        let ran = Helper::new(
            "sh",
            ["-c", "echo first >&2; echo 'last reason' >&2; exit 3"],
            Capture::Errors,
        )
        .run(soon(), &CancellationToken::new())
        .await
        .unwrap();
        assert!(!ran.success());
        assert_eq!(ran.reason(), "last reason");
    }
}
