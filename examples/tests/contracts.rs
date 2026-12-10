//! Common fixtures check the native API and supply installed-Python comparisons.
#![forbid(unsafe_code)]
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "invalid fixtures must fail the test")]

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use roomkit_tools_core::ToolError;
use roomkit_tools_fs::{
    CopyTool, DiffTool, EditTool, GlobTool, GrepTool, ListTool, MakeDirectoryTool, MoveTool,
    PatchTool, ReadTool, Workspace, WriteTool,
};
use roomkit_tools_process::{
    OutputLimits, OutputStore, ProcessLimits, ProcessSession, ProcessStatusInput, ShellLimits,
    ShellTool,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const FIXTURE: &str = include_str!("../../tests/fixtures/contracts.json");
const OWNER: &str = "contract-host";

fn input<T: DeserializeOwned>(arguments: &Value) -> Result<T, ToolError> {
    serde_json::from_value(arguments.clone())
        .map_err(|error| ToolError::InvalidInput(error.to_string()))
}

async fn invoke(
    root: &Path,
    workspace: &Workspace,
    manager: &ProcessSession,
    outputs: Option<&OutputStore>,
    step: &Value,
    token: &CancellationToken,
) -> Result<Value, ToolError> {
    let arguments = &step["input"];
    macro_rules! call {
        ($tool:expr, $method:ident) => {
            Ok(serde_json::to_value($tool.$method(input(arguments)?, token).await?).unwrap())
        };
    }
    macro_rules! process {
        ($method:ident) => {
            Ok(serde_json::to_value(
                manager
                    .$method(Some(OWNER), input(arguments)?, token)
                    .await?,
            )
            .unwrap())
        };
    }
    match step["tool"].as_str().unwrap() {
        "read" => call!(ReadTool::new(root).await?, read),
        "list" => call!(ListTool::new(root).await?, list),
        "glob" => call!(GlobTool::new(root).await?, glob),
        "grep" => call!(GrepTool::new(root).await?, grep),
        "diff" => call!(DiffTool::new(root).await?, diff),
        "write" => call!(WriteTool::from_workspace(workspace.clone()), write),
        "edit" => call!(EditTool::from_workspace(workspace.clone()), edit),
        "patch" => call!(PatchTool::from_workspace(workspace.clone()), patch),
        "move" => call!(MoveTool::from_workspace(workspace.clone()), r#move),
        "copy" => call!(CopyTool::from_workspace(workspace.clone()), copy),
        "make_directory" => call!(
            MakeDirectoryTool::from_workspace(workspace.clone()),
            make_directory
        ),
        "shell" => {
            let limits = ShellLimits {
                max_output_bytes: 8,
                ..ShellLimits::default()
            };
            let mut tool = ShellTool::new(root).await?.with_limits(limits)?;
            if let Some(outputs) = outputs {
                tool = tool.with_output_store(outputs.clone());
            }
            Ok(
                serde_json::to_value(tool.shell_owned(OWNER, input(arguments)?, token).await?)
                    .unwrap(),
            )
        }
        "output_read" => Ok(serde_json::to_value(
            outputs
                .unwrap()
                .read(Some(OWNER), input(arguments)?, token)
                .await?,
        )
        .unwrap()),
        "output_forget" => Ok(serde_json::to_value(
            outputs
                .unwrap()
                .forget(Some(OWNER), input(arguments)?, token)
                .await?,
        )
        .unwrap()),
        "process_start" => process!(start),
        "process_status" => process!(status),
        "process_read" => process!(read),
        "process_write" => process!(write),
        "process_stop" => process!(stop),
        name => Err(ToolError::InvalidInput(format!(
            "unknown fixture tool: {name}"
        ))),
    }
}

fn error_name(error: &ToolError) -> &str {
    match error {
        ToolError::InvalidInput(_) => "invalid_input",
        ToolError::AccessRefused(_) => "refused",
        ToolError::LimitExceeded(_) => "limit",
        ToolError::UnsupportedResource(_) => "unsupported",
        ToolError::Cancelled => "cancelled",
        ToolError::Io { .. } => "io",
        _ => "unknown",
    }
}

/// No result names a host path: the root anywhere fails the test, and
/// `path`, `to` and `cwd` must be relative: results name files and
/// directories relative to the workspace.
fn normalize(value: &mut Value, root: &str, key: Option<&str>) {
    match value {
        Value::String(text) => {
            let absolute =
                matches!(key, Some("path" | "to" | "cwd")) && Path::new(text).is_absolute();
            assert!(
                !absolute && !text.contains(root),
                "host path in a result at {key:?}: {text}"
            );
        }
        Value::Array(values) => values.iter_mut().for_each(|v| normalize(v, root, key)),
        Value::Object(values) => values
            .iter_mut()
            .for_each(|(k, v)| normalize(v, root, Some(k))),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn bytes(value: &Value) -> Vec<u8> {
    match value.as_str() {
        Some(text) => text.as_bytes().to_vec(),
        None => serde_json::from_value(value.clone()).unwrap(),
    }
}

fn snapshot(root: &Path, directory: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            snapshot(root, &path, files);
        } else {
            files.insert(
                path.strip_prefix(root)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned(),
                std::fs::read(path).unwrap(),
            );
        }
    }
}

async fn wait(manager: &ProcessSession, expected: &Value) {
    // Synchronize on observed output/state, never on a guessed process delay.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let observed = manager
                .status(
                    Some(OWNER),
                    ProcessStatusInput {
                        process_id: Some("p1".into()),
                    },
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            let observed = serde_json::to_value(observed).unwrap();
            if expected
                .as_object()
                .unwrap()
                .iter()
                .all(|(key, value)| observed.pointer(key).is_some_and(|actual| actual == value))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn shared_contracts() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    let mut reports = BTreeMap::new();
    for case in fixture["cases"].as_array().unwrap() {
        let directory = tempfile::Builder::new()
            .prefix("tool contracts ")
            .tempdir()
            .unwrap();
        let root = directory.path().canonicalize().unwrap();
        run_case(&root, case, &mut reports).await;
    }
    if let Ok(path) = std::env::var("ROOMKIT_CONTRACT_RESULTS") {
        std::fs::write(
            path,
            serde_json::to_vec(&json!({"fixture": fixture, "reports": reports})).unwrap(),
        )
        .unwrap();
    }
}

async fn run_case(root: &Path, case: &Value, reports: &mut BTreeMap<String, Value>) {
    let name = case["name"].as_str().unwrap();
    for (path, content) in case["files"].as_object().unwrap() {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes(content)).unwrap();
    }
    let workspace = Workspace::new(root).await.unwrap();
    let storage = tempfile::tempdir().unwrap();
    let outputs = if case["outputs"] == true {
        let limits = OutputLimits {
            max_read_bytes: 3,
            ..OutputLimits::default()
        };
        Some(
            OutputStore::new(Some(storage.path()), limits)
                .await
                .unwrap(),
        )
    } else {
        None
    };
    let limits = ProcessLimits {
        max_output_bytes: 8,
        max_read_bytes: 3,
        ..ProcessLimits::default()
    };
    let mut manager = ProcessSession::new(root)
        .await
        .unwrap()
        .with_limits(limits)
        .unwrap();
    if let Some(outputs) = &outputs {
        manager = manager.with_output_store(outputs.clone()).unwrap();
    }
    let mut results = Vec::new();
    for step in case["steps"].as_array().unwrap() {
        if let Some(expected) = step.get("wait") {
            wait(&manager, expected).await;
        }
        let token = CancellationToken::new();
        if step["cancelled"] == true {
            token.cancel();
        }
        let mut result =
            match invoke(root, &workspace, &manager, outputs.as_ref(), step, &token).await {
                Ok(output) => output,
                Err(error) => json!({"error": error_name(&error)}),
            };
        normalize(&mut result, root.to_str().unwrap(), None);
        for (pointer, expected) in step["expect"].as_object().unwrap() {
            assert_eq!(result.pointer(pointer), Some(expected), "{name}: {step}");
        }
        results.push(result);
    }
    assert!(manager.close().await);
    if let Some(outputs) = outputs {
        assert!(outputs.close().await);
    }
    let mut files = BTreeMap::new();
    snapshot(root, root, &mut files);
    let expected = case
        .get("files_after")
        .unwrap_or(&case["files"])
        .as_object()
        .unwrap()
        .iter()
        .map(|(path, value)| (path.clone(), bytes(value)))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(files, expected, "{name}: final file bytes");
    reports.insert(name.into(), json!({"results": results, "files": files}));
}
