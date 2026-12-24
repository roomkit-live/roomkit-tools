//! What differs on Windows: the shell that is found, how it receives a
//! command, and the job object that holds a command's processes.
#![cfg(windows)]
#![expect(clippy::unwrap_used, reason = "a broken fixture must fail the test")]

use std::path::Path;
use std::time::Duration;

use roomkit_tools_core::ToolError;
use roomkit_tools_process::{
    JobEnds, ProcessEnd, ProcessReadInput, ProcessSession, ProcessStartInput, ProcessStatusInput,
    ShellInput, ShellLimits, ShellResult, ShellTool,
};
use tokio_util::sync::CancellationToken;

async fn run(tool: &ShellTool, command: &str) -> ShellResult {
    tool.shell(ShellInput::new(command), &CancellationToken::new())
        .await
        .unwrap()
        .data
}

async fn tool(root: &Path, limits: ShellLimits) -> ShellTool {
    let tool = ShellTool::new(root).await.unwrap();
    tool.with_limits(limits).unwrap()
}

fn keeping() -> ShellLimits {
    ShellLimits {
        keep_background_jobs: true,
        ..ShellLimits::default()
    }
}

/// The next end told within `limit`.
async fn next(ends: &mut JobEnds, limit: Duration) -> Option<ProcessEnd> {
    use futures_core::Stream;
    let next = std::future::poll_fn(|context| std::pin::Pin::new(&mut *ends).poll_next(context));
    let end = tokio::time::timeout(limit, next).await.ok()?;
    end.map(|end| end.end)
}

const LONG: Duration = Duration::from_secs(10);

/// Whether `mark` appears in `root` within the time its job takes.
async fn marked(root: &Path) -> bool {
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    root.join("mark").exists()
}

/// Leaves a job that writes `mark` after a while.
const JOB: &str = "(sleep 1; echo done > mark) > /dev/null 2>&1 &";

#[tokio::test]
async fn a_command_reaches_the_shell_as_it_was_written() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.txt"), "").unwrap();
    std::fs::write(root.path().join("b.txt"), "").unwrap();
    let tool = tool(root.path(), ShellLimits::default()).await;
    for (command, expected) in [
        ("echo *.txt", "a.txt b.txt"),
        ("echo '*.txt'", "*.txt"),
        (r#"printf '%s' "say \"hi\"""#, r#"say "hi""#),
        (r"printf '%s' 'C:\Users\new\table'", r"C:\Users\new\table"),
        (r#"printf '%s' '\\' "\\\\""#, r"\\\\"),
        (r"printf '%s' '{a,b}' '~' '@x' '%PATH%'", "{a,b}~@x%PATH%"),
        ("printf '%s' 'é漢字🙂'", "é漢字🙂"),
        ("printf one\nprintf two", "onetwo"),
        ("cat <<'EOF'\nliteral $HOME `x`\nEOF", "literal $HOME `x`"),
        ("echo \"${ROOMKIT_TOOLS_COMMAND-unset}\"", "unset"),
    ] {
        let result = run(&tool, command).await;
        assert_eq!(result.stderr.text, "", "{command}");
        assert_eq!(result.stdout.text.trim_end(), expected, "{command}");
    }
    let result = run(&tool, "exit 7").await;
    assert_eq!((result.exit_code, result.signal), (Some(7), None));
}

#[tokio::test]
async fn a_command_longer_than_windows_takes_is_refused_in_words() {
    let root = tempfile::tempdir().unwrap();
    let limits = ShellLimits {
        max_command_bytes: 1 << 20,
        ..ShellLimits::default()
    };
    let tool = tool(root.path(), limits).await;
    let long = |count| format!("printf {} | wc -c", "x".repeat(count));
    assert_eq!(run(&tool, &long(31_000)).await.stdout.text.trim(), "31000");
    let refused = tool
        .shell(ShellInput::new(long(40_000)), &CancellationToken::new())
        .await;
    let Err(ToolError::LimitExceeded(message)) = refused else {
        panic!("{refused:?}");
    };
    assert!(message.contains("write the script to a file"), "{message}");
}

#[tokio::test]
async fn an_exit_a_timeout_and_a_cancellation_stop_what_the_command_started() {
    for (command, timeout_ms, cancelled) in [
        (JOB.to_owned(), 10_000, false),
        (format!("{JOB} sleep 60"), 500, false),
        (format!("{JOB} sleep 60"), 10_000, true),
    ] {
        let root = tempfile::tempdir().unwrap();
        let tool = tool(root.path(), ShellLimits::default()).await;
        let mut input = ShellInput::new(command.clone());
        input.timeout_ms = std::num::NonZeroU64::new(timeout_ms);
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let (result, ()) = tokio::join!(tool.shell(input, &cancel), async move {
            if cancelled {
                tokio::time::sleep(Duration::from_millis(500)).await;
                stop.cancel();
            }
        });
        if cancelled {
            assert!(matches!(result, Err(ToolError::Cancelled)), "{result:?}");
        } else {
            let result = result.unwrap().data;
            assert_eq!(result.timed_out, timeout_ms == 500);
            let code = (timeout_ms != 500).then_some(0);
            assert_eq!((result.exit_code, result.signal), (code, None));
        }
        assert!(!marked(root.path()).await, "{command}: its job ran on");
    }
}

#[tokio::test]
async fn dropping_a_call_stops_its_command() {
    let root = tempfile::tempdir().unwrap();
    let tool = tool(root.path(), ShellLimits::default()).await;
    let command = format!("{JOB} sleep 60");
    let dropped = tokio::time::timeout(Duration::from_millis(500), run(&tool, &command)).await;
    assert!(dropped.is_err());
    assert!(!marked(root.path()).await);
}

#[tokio::test]
async fn a_kept_job_runs_on_and_its_end_is_told_once() {
    let root = tempfile::tempdir().unwrap();
    let tool = tool(root.path(), keeping()).await;
    let mut ends = tool.ends();
    // Leaves no job: the console host that outlives it is not one.
    assert_eq!(
        run(&tool, "echo ready").await.stdout.text.trim_end(),
        "ready"
    );
    assert_eq!(run(&tool, JOB).await.exit_code, Some(0));
    assert_eq!(next(&mut ends, LONG).await, Some(ProcessEnd::Exited));
    assert!(root.path().join("mark").exists());
    assert_eq!(next(&mut ends, Duration::from_millis(700)).await, None);
}

#[tokio::test]
async fn closing_stops_the_kept_jobs_and_detaching_lets_them_run() {
    for detach in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let tool = tool(root.path(), keeping()).await;
        let mut ends = tool.ends();
        run(&tool, JOB).await;
        if detach {
            assert!(tool.detach().await);
        } else {
            assert!(tool.close().await);
            assert_eq!(next(&mut ends, LONG).await, Some(ProcessEnd::Stopped));
        }
        assert_eq!(marked(root.path()).await, detach);
    }
}

#[tokio::test]
async fn a_kept_job_still_writes_to_the_output_the_call_gave_up() {
    let root = tempfile::tempdir().unwrap();
    let tool = tool(root.path(), keeping()).await;
    let mut ends = tool.ends();
    // Far more than a pipe holds: the writes would block with no reader,
    // and fail with none left.
    let command = "(sleep 1; head -c 1048576 /dev/zero && echo done > mark) & echo ready";
    let result = run(&tool, command).await;
    assert_eq!(result.stdout.text.trim_end(), "ready");
    assert!(!result.output_complete);
    assert_eq!(next(&mut ends, LONG).await, Some(ProcessEnd::Exited));
    assert!(root.path().join("mark").exists());
}

#[test]
fn a_detached_process_does_not_keep_the_host_from_exiting() {
    let root = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let session = ProcessSession::new(root.path()).await.unwrap();
        let input = ProcessStartInput::new("sleep 20");
        let cancel = CancellationToken::new();
        session.start(None, input, &cancel).await.unwrap();
        assert!(session.detach().await);
    });
    // Waits for every blocking read the runtime started.
    drop(runtime);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn a_timeout_keeps_what_was_written_and_reads_without_a_signal() {
    let root = tempfile::tempdir().unwrap();
    let tool = tool(root.path(), ShellLimits::default()).await;
    let mut input = ShellInput::new("printf started; sleep 60");
    input.timeout_ms = std::num::NonZeroU64::new(4_000);
    let result = tool.shell(input, &CancellationToken::new()).await.unwrap();
    assert_eq!(
        result.text,
        "exit_code=null, timed_out=true\nstdout:\nstarted\n"
    );
    assert!(result.data.output_complete);
}

#[tokio::test]
async fn a_command_moved_to_the_background_loses_and_repeats_no_output() {
    let root = tempfile::tempdir().unwrap();
    let session = ProcessSession::new(root.path()).await.unwrap();
    let cancel = CancellationToken::new();
    let limits = ShellLimits {
        default_timeout_ms: 4_000,
        background_on_timeout: true,
        ..ShellLimits::default()
    };
    let tool = ShellTool::new(root.path()).await.unwrap();
    let tool = tool.with_processes(session.clone());
    let tool = tool.with_limits(limits).unwrap();
    let command = "seq 1 200; while [ ! -e go ]; do sleep 0.1; done; seq 201 400; exit 3";
    let moved = run(&tool, command).await;
    let id = moved.process_id.expect("the command was not moved");
    assert!(!moved.stdout.text.is_empty(), "nothing before the move");
    let mut ends = session.ends();
    std::fs::write(root.path().join("go"), "").unwrap();
    assert_eq!(next(&mut ends, LONG).await, Some(ProcessEnd::Exited));
    let status = session
        .status(None, ProcessStatusInput::default(), &cancel)
        .await
        .unwrap();
    assert_eq!(status.data.processes[0].exit_code, Some(3));
    let read = session
        .read(None, ProcessReadInput::new(id), &cancel)
        .await
        .unwrap();
    let whole = moved.stdout.text + &read.data.stdout.text;
    let lines: Vec<u32> = whole.lines().map(|line| line.parse().unwrap()).collect();
    assert_eq!(lines, (1..=400).collect::<Vec<_>>());
}

/// Set for a copy of this test that stands for a host: the workspace it uses.
const HOST: &str = "ROOMKIT_TOOLS_TEST_HOST";

/// A host that ends without a destructor takes its commands with it.
#[tokio::test]
async fn a_host_that_ends_abruptly_leaves_nothing_running() {
    if let Some(root) = std::env::var_os(HOST) {
        let session = ProcessSession::new(Path::new(&root)).await.unwrap();
        let input = ProcessStartInput::new("echo up > started; sleep 1; echo done > mark");
        let cancel = CancellationToken::new();
        session.start(None, input, &cancel).await.unwrap();
        while !Path::new(&root).join("started").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        std::process::exit(9);
    }
    let root = tempfile::tempdir().unwrap();
    let name = "a_host_that_ends_abruptly_leaves_nothing_running";
    let host = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact"])
        .env(HOST, root.path())
        .output()
        .unwrap();
    assert_eq!(host.status.code(), Some(9));
    assert!(root.path().join("started").exists());
    assert!(!marked(root.path()).await);
}
