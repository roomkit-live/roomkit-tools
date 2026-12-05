//! The test verdict, output and trusted runner arguments reach the caller together.
#![cfg(unix)]

mod call;

use roomkit_ai::ToolResult;
use roomkit_tools_process::ShellTool;
use roomkit_tools_roomkit::RunTests;
use serde_json::json;

#[tokio::test]
async fn real_exit_status_survives_a_long_log_and_arguments_stay_literal()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let tool = RunTests::new(ShellTool::new(root.path()).await?);
    let script = "i=1; while [ $i -le 30 ]; do echo line-$i; i=$((i+1)); done; printf '%s' \"$2\" >&2; exit \"$1\"";
    let literal = "a ' quote | tail -1; ${HOME}";
    for (code, verdict) in [(0, "passed"), (17, "failed")] {
        let args = json!({"program":"sh", "args":["-c",script,"runner",code.to_string(),literal]});
        let (answer, data) = call::run(&tool, "room", "agent", "run_tests", args).await?;
        let ToolResult::Text(text) = answer else {
            return Err("test report should be text".into());
        };
        assert!(text.contains(&format!("verdict={verdict} exit_code={code}")));
        assert!(text.contains("line-16\n") && !text.contains("line-15\n"));
        assert!(text.contains("line-30") && text.contains(literal));

        assert_eq!(data["verdict"], verdict);
        assert_eq!(data["exit_code"], code);
        assert!(data["duration_ms"].is_u64());
    }
    Ok(())
}

#[tokio::test]
async fn a_timeout_cannot_pass() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let tool = RunTests::new(ShellTool::new(root.path()).await?);
    let (_, data) = call::run(
        &tool,
        "room",
        "agent",
        "run_tests",
        json!({"program":"sleep","args":["5"],"timeout_ms":30}),
    )
    .await?;
    assert_eq!(data["verdict"], "timed_out");
    assert_eq!(data["timed_out"], true);
    Ok(())
}
