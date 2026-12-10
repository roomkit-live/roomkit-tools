//! Actual RoomKit turns create, add, edit and remove file-backed orders.

#![expect(clippy::unwrap_used, reason = "a broken fixture must fail the test")]

mod common;
mod served;

use std::sync::Arc;

use roomkit::RoomKit;
use roomkit::model::{
    ChannelId, ChannelType, EventContent, EventType, InboundMessage, Metadata, RoomId, TextContent,
    ToolCallOutcome,
};
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit_ai::testing::{ScriptedProvider, ScriptedRound};
use roomkit_ai::{Tool, ToolEntry, ToolError, ToolResult};
use roomkit_tools_fs::{
    CopyTool, EditTool, MakeDirectoryTool, MoveTool, PatchTool, ReadTool, TrashTool, Workspace,
    WriteTool,
};
use roomkit_tools_process::ShellTool;
use roomkit_tools_roomkit::{Edit, MakeDirectory, Move, Patch, Read, Shell, Trash, Write};
use serde_json::{Value, json};

fn script() -> [ScriptedRound; 6] {
    [
        ScriptedRound::calling(
            "",
            [(
                "c1",
                "write",
                r#"{"path":"orders.txt","content":"Orders\n43 | Taylor | 2 notebooks\n"}"#,
            )],
        ),
        ScriptedRound::calling(
            "",
            [(
                "c2",
                "edit",
                r#"{"path":"orders.txt","old_text":"Orders\n","new_text":"Orders\n44 | Alice | 1 pen\n"}"#,
            )],
        ),
        ScriptedRound::calling(
            "",
            [(
                "c3",
                "edit",
                r#"{"path":"orders.txt","old_text":"43 | Taylor | 2 notebooks","new_text":"43 | Taylor | 3 notebooks"}"#,
            )],
        ),
        ScriptedRound::calling(
            "",
            [(
                "c4",
                "edit",
                r#"{"path":"orders.txt","old_text":"44 | Alice | 1 pen\n","new_text":""}"#,
            )],
        ),
        ScriptedRound::calling("", [("c5", "read", r#"{"path":"orders.txt"}"#)]),
        ScriptedRound::answering("Order 43 is for three notebooks; order 44 was removed."),
    ]
}

async fn scenario(block_mutations: bool) -> (Vec<String>, Vec<ToolCallOutcome>, Option<String>) {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(root.path()).await.unwrap();
    let model = ScriptedProvider::new(script());
    let id = ChannelId::new("assistant").unwrap();
    let tools: Vec<ToolEntry> = vec![
        ToolEntry::Tool(Arc::new(Write::new(WriteTool::from_workspace(
            workspace.clone(),
        )))),
        ToolEntry::Tool(Arc::new(Edit::new(EditTool::from_workspace(workspace)))),
        ToolEntry::Tool(Arc::new(Read::new(
            ReadTool::new(root.path()).await.unwrap(),
        ))),
    ];
    let agent = common::agent(&id, &model, tools).unwrap();
    let kit = RoomKit::new(roomkit::RoomKitOptions::default());
    if block_mutations {
        common::refuse(&kit, &["write", "edit"], "File mutations are disabled").unwrap();
    }
    let chat = RecordingTransport::new(
        ChannelId::new("chat").unwrap(),
        ChannelType::WEBSOCKET,
        RecordingTransportOptions::default(),
    );
    kit.register_channel(chat.clone()).unwrap();
    kit.register_channel(agent).unwrap();
    let conversation = RoomId::new("example").unwrap();
    common::attach(&kit, &conversation, [chat.channel_id(), &id])
        .await
        .unwrap();
    let result = kit
        .process_inbound(
            InboundMessage::new(
                chat.channel_id().clone(),
                "alice",
                TextContent::new(
                    "Create, add, update and remove sample customer orders, then read the file.",
                ),
            ),
            roomkit::ProcessInboundOptions {
                room_id: Some(conversation.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(result.error.is_none(), "{result:?}");
    roomkit::testing::idle(&kit).await;
    let requests = model.requests();
    assert_eq!(requests.len(), 6);
    assert_eq!(
        requests[0]
            .tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>(),
        // The kit declares read_stored_result beside an agent's own tools,
        // to page through an outcome it stored (roomkit-rs RMK-1228, as Python's).
        ["write", "edit", "read", "read_stored_result"]
    );
    let results = requests[5]
        .messages
        .iter()
        .filter(|message| message.tool_result().is_some())
        .map(roomkit_ai::AiMessage::text)
        .collect();
    let outcomes = chat
        .deliveries()
        .iter()
        .filter(|delivery| delivery.event.r#type == EventType::ToolCallEnd)
        .filter_map(|delivery| {
            if let EventContent::ToolCall(call) = &delivery.event.content {
                call.outcome
            } else {
                None
            }
        })
        .collect();
    let contents = std::fs::read_to_string(root.path().join("orders.txt")).ok();
    assert_eq!(
        std::fs::read_dir(root.path()).unwrap().count(),
        usize::from(!block_mutations)
    );
    kit.close().await.unwrap();
    (results, outcomes, contents)
}

#[tokio::test]
async fn agent_mutations_reach_the_file_and_the_model_receives_the_real_results() {
    let (results, outcomes, contents) = scenario(false).await;
    assert_eq!(outcomes, [ToolCallOutcome::Served; 5]);
    assert_eq!(
        contents.as_deref(),
        Some("Orders\n43 | Taylor | 3 notebooks\n")
    );
    // The model reads each tool's text alone.
    assert!(
        results[0].starts_with("write \"orders.txt\": created=true, changed=true,"),
        "{}",
        results[0]
    );
    for result in &results[1..4] {
        assert!(
            result.starts_with("edit \"orders.txt\": replacements=1, changed=true,"),
            "{result}"
        );
    }
    let read = &results[4];
    assert!(
        read.starts_with("1: Orders\n2: 43 | Taylor | 3 notebooks\n[revision=sha256:"),
        "{read}"
    );
}

#[tokio::test]
async fn roomkit_can_refuse_mutations_before_any_file_is_created() {
    let (results, outcomes, contents) = scenario(true).await;
    assert_eq!(&outcomes[..4], [ToolCallOutcome::Refused; 4]);
    assert!(contents.is_none());
    for result in &results[..4] {
        assert!(result.contains("File mutations are disabled"), "{result}");
    }
}

fn arguments(input: Value) -> Metadata {
    serde_json::from_value(input).unwrap()
}

#[tokio::test]
async fn revision_round_trip_refuses_stale_calls_and_accepts_a_fresh_read() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("notes");
    std::fs::write(&path, "count=1\nowner=Alex\n").unwrap();
    let read = Read::new(ReadTool::new(root.path()).await.unwrap());
    let workspace = Workspace::new(root.path()).await.unwrap();
    let edit = Edit::new(EditTool::from_workspace(workspace.clone()));
    let write = Write::new(WriteTool::from_workspace(workspace));
    let (text, original) =
        served::call(&read, "read", arguments(json!({"path":"notes", "limit":1})))
            .await
            .unwrap();
    let revision = &original["revision"];
    assert!(revision.as_str().unwrap().starts_with("sha256:"));
    // The model reads the revision in the text, to pass it on.
    let ToolResult::Text(text) = text else {
        panic!("expected the text alone, got {text:?}")
    };
    assert!(text.contains(revision.as_str().unwrap()), "{text}");
    assert!(
        edit.definition().parameters["properties"]
            .get("expected_revision")
            .is_some()
    );
    std::fs::write(&path, "count=1\nowner=Drew\n").unwrap();
    let stale_edit = json!({"path":"notes", "old_text":"count=1", "new_text":"count=2", "expected_revision":revision});
    assert!(matches!(
        edit.handler("edit".into(), arguments(stale_edit.clone()))
            .await,
        Err(ToolError::Refused(_))
    ));
    let stale_write = json!({"path":"notes", "content":"replaced", "overwrite":true, "expected_revision":revision});
    assert!(matches!(
        write.handler("write".into(), arguments(stale_write)).await,
        Err(ToolError::Refused(_))
    ));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "count=1\nowner=Drew\n"
    );
    let (_, current) = served::call(&read, "read", arguments(json!({"path":"notes"})))
        .await
        .unwrap();
    let mut fresh = stale_edit;
    fresh["expected_revision"] = current["revision"].clone();
    let (_, changed) = served::call(&edit, "edit", arguments(fresh)).await.unwrap();
    assert_eq!(changed["changed"], true);
    assert_ne!(changed["revision"], current["revision"]);
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "count=2\nowner=Drew\n"
    );
}

#[tokio::test]
async fn adapters_keep_overwrite_and_ambiguity_refusals_and_decline_other_tools() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(root.path()).await.unwrap();
    let write = Write::new(WriteTool::from_workspace(workspace.clone()));
    let edit = Edit::new(EditTool::from_workspace(workspace));
    assert_eq!(write.definition().name, "write");
    assert_eq!(edit.definition().name, "edit");
    let make_write = || arguments(json!({"path":"orders", "content":"a a"}));
    assert!(matches!(
        write.handler("write".into(), make_write()).await,
        Ok(ToolResult::Text(_))
    ));
    assert!(matches!(
        write.handler("write".into(), make_write()).await,
        Err(ToolError::Refused(_))
    ));
    assert!(matches!(
        edit.handler(
            "edit".into(),
            arguments(json!({"path":"orders", "old_text":"a", "new_text":"b"}))
        )
        .await,
        Err(ToolError::Refused(_))
    ));
    edit.handler(
        "edit".into(),
        arguments(json!({"path":"orders", "old_text":"a", "new_text":"b", "replace_all":true})),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(root.path().join("orders")).unwrap(),
        "b b"
    );
    assert!(matches!(
        edit.handler("write".into(), make_write()).await,
        Err(ToolError::UnservedToolCall(_))
    ));
    assert!(matches!(
        write
            .handler(
                "edit".into(),
                arguments(json!({"path":"orders", "old_text":"b b", "new_text":""}))
            )
            .await,
        Err(ToolError::UnservedToolCall(_))
    ));
    assert_eq!(
        std::fs::read_to_string(root.path().join("orders")).unwrap(),
        "b b"
    );
}

#[tokio::test]
async fn only_the_tools_that_edit_files_declare_they_change_state() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(root.path()).await.unwrap();
    let write = Write::new(WriteTool::from_workspace(workspace.clone()));
    let edit = Edit::new(EditTool::from_workspace(workspace));
    let patch = Patch::new(PatchTool::new(root.path()).await.unwrap());
    let read = Read::new(ReadTool::new(root.path()).await.unwrap());
    let shell = Shell::new(ShellTool::new(root.path()).await.unwrap());
    assert!(write.definition().changes_state && edit.definition().changes_state);
    assert!(patch.definition().changes_state);
    assert!(!read.definition().changes_state && !shell.definition().changes_state);
    let workspace = Workspace::new(root.path()).await.unwrap();
    let entries: [&dyn Tool; 4] = [
        &Move::new(MoveTool::from_workspace(workspace.clone())),
        &roomkit_tools_roomkit::Copy::new(CopyTool::from_workspace(workspace.clone())),
        &MakeDirectory::new(MakeDirectoryTool::from_workspace(workspace.clone())),
        &Trash::new(TrashTool::from_workspace(workspace)),
    ];
    for tool in entries {
        assert!(
            tool.definition().changes_state,
            "{}",
            tool.definition().name
        );
    }
}

/// A downloaded file filed where the person agreed, a copy kept, and the
/// refusals the model reads: nothing replaced, no root to the trash. No
/// call here can succeed in putting anything in the system's trash.
#[tokio::test]
async fn a_download_is_filed_copied_and_never_overwrites() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("Downloads")).unwrap();
    std::fs::write(root.path().join("Downloads/report.pdf"), "%PDF-1.7").unwrap();
    let workspace = Workspace::new(root.path()).await.unwrap();
    let directories = MakeDirectory::new(MakeDirectoryTool::from_workspace(workspace.clone()));
    let mover = Move::new(MoveTool::from_workspace(workspace.clone()));
    let copy = roomkit_tools_roomkit::Copy::new(CopyTool::from_workspace(workspace.clone()));
    let trash = Trash::new(TrashTool::from_workspace(workspace));
    assert_eq!(
        [&directories as &dyn Tool, &mover, &copy, &trash].map(|tool| tool.definition().name),
        ["make_directory", "move", "copy", "trash"]
    );
    let (_, created) = served::call(
        &directories,
        "make_directory",
        arguments(json!({"path":"Documents/pdf"})),
    )
    .await
    .unwrap();
    assert_eq!(
        created,
        json!({"path":"Documents/pdf", "created":true, "created_directories":["Documents", "Documents/pdf"]})
    );
    let filing = json!({"source":"Downloads/report.pdf", "destination":"Documents/pdf/report.pdf"});
    let (text, filed) = served::call(&mover, "move", arguments(filing.clone()))
        .await
        .unwrap();
    assert_eq!(
        filed,
        json!({"source":"Downloads/report.pdf", "destination":"Documents/pdf/report.pdf", "kind":"file", "created_directories":[]})
    );
    let ToolResult::Text(text) = text else {
        panic!("expected the text alone, got {text:?}")
    };
    assert_eq!(
        text,
        "move \"Downloads/report.pdf\" to \"Documents/pdf/report.pdf\": file\n"
    );
    let (_, copied) = served::call(
        &copy,
        "copy",
        arguments(
            json!({"source":"Documents/pdf/report.pdf", "destination":"Downloads/report.pdf"}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(copied["bytes"], 8);
    // The copy now holds the downloaded file's place: moving it back is refused.
    let back = json!({"source":"Documents/pdf/report.pdf", "destination":"Downloads/report.pdf"});
    let refused = mover.handler("move".into(), arguments(back)).await;
    assert!(
        matches!(&refused, Err(ToolError::Refused(words)) if words.contains("nothing is overwritten")),
        "{refused:?}"
    );
    for path in [".", "Downloads/missing.pdf", "../outside.pdf"] {
        let refused = trash
            .handler("trash".into(), arguments(json!({"path":path})))
            .await;
        assert!(
            matches!(refused, Err(ToolError::Refused(_))),
            "{path}: {refused:?}"
        );
    }
    assert!(matches!(
        mover.handler("copy".into(), arguments(filing)).await,
        Err(ToolError::UnservedToolCall(_))
    ));
    assert_eq!(
        std::fs::read_to_string(root.path().join("Documents/pdf/report.pdf")).unwrap(),
        "%PDF-1.7"
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("Downloads/report.pdf")).unwrap(),
        "%PDF-1.7"
    );
}

/// The third identical call is refused, unless a served edit came between: a
/// test rerun after each correction is no loop.
#[tokio::test]
async fn a_command_rerun_after_each_edit_is_not_refused() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("v"), "a").unwrap();
    let call = |id: &'static str, name: &'static str, arguments: &'static str| {
        ScriptedRound::calling("", [(id, name, arguments)])
    };
    let model = ScriptedProvider::new([
        call("c1", "shell", r#"{"command":"cat v"}"#),
        call(
            "e1",
            "edit",
            r#"{"path":"v","old_text":"a","new_text":"b"}"#,
        ),
        call("c2", "shell", r#"{"command":"cat v"}"#),
        call(
            "e2",
            "edit",
            r#"{"path":"v","old_text":"b","new_text":"c"}"#,
        ),
        call("c3", "shell", r#"{"command":"cat v"}"#),
        ScriptedRound::answering("Done."),
    ]);
    let id = ChannelId::new("assistant").unwrap();
    let tools: Vec<ToolEntry> = vec![
        ToolEntry::Tool(Arc::new(Edit::new(
            EditTool::new(root.path()).await.unwrap(),
        ))),
        ToolEntry::Tool(Arc::new(Shell::new(
            ShellTool::new(root.path()).await.unwrap(),
        ))),
    ];
    let agent = common::agent(&id, &model, tools).unwrap();
    let kit = RoomKit::new(roomkit::RoomKitOptions::default());
    let chat = RecordingTransport::new(
        ChannelId::new("chat").unwrap(),
        ChannelType::WEBSOCKET,
        RecordingTransportOptions::default(),
    );
    kit.register_channel(chat.clone()).unwrap();
    kit.register_channel(agent).unwrap();
    let conversation = RoomId::new("example").unwrap();
    common::attach(&kit, &conversation, [chat.channel_id(), &id])
        .await
        .unwrap();
    kit.process_inbound(
        InboundMessage::new(
            chat.channel_id().clone(),
            "alice",
            TextContent::new("Fix it and check."),
        ),
        roomkit::ProcessInboundOptions {
            room_id: Some(conversation.clone()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    roomkit::testing::idle(&kit).await;
    let requests = model.requests();
    let last = requests.last().unwrap();
    let third = last
        .messages
        .iter()
        .rfind(|message| message.tool_result().is_some())
        .unwrap()
        .text();
    assert!(third.contains("exit_code=0"), "{third}");
    assert!(!third.contains("EXACT arguments"), "{third}");
    assert_eq!(std::fs::read_to_string(root.path().join("v")).unwrap(), "c");
    kit.close().await.unwrap();
}
