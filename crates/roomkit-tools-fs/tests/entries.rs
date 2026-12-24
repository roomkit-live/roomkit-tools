//! Moving, copying and making directories: outcomes, refusals that leave
//! every entry as it was, bounds, cancellation and shared serialization.
//! The `trash` tool's own tests, in its module, use a stand-in for the
//! system's trash: none is here, so that no test fills the developer's.

use std::path::{Path, PathBuf};

use roomkit_tools_core::ToolError;
use roomkit_tools_fs::{
    CopyInput, CopyLimits, CopyResult, CopyTool, MakeDirectoryInput, MakeDirectoryResult,
    MakeDirectoryTool, MoveInput, MoveLimits, MoveResult, MoveTool, PathKind, TrashTool, Workspace,
};
use tokio_util::sync::CancellationToken;

/// A workspace holding `Downloads/report.pdf` and a `Documents` directory.
#[expect(clippy::unwrap_used, reason = "a fixture must be created successfully")]
fn downloads() -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let base = directory.path().canonicalize().unwrap();
    std::fs::create_dir_all(base.join("Downloads")).unwrap();
    std::fs::create_dir_all(base.join("Documents")).unwrap();
    std::fs::write(base.join("Downloads/report.pdf"), "%PDF-1.7 report").unwrap();
    (directory, base)
}

/// The names in `directory`, sorted, hidden entries included.
#[expect(
    clippy::unwrap_used,
    reason = "a directory the test made must be readable"
)]
fn names(directory: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn refused<T: std::fmt::Debug>(result: &Result<T, ToolError>, what: &str) {
    assert!(
        matches!(result, Err(ToolError::AccessRefused(_))),
        "{what}: {result:?}"
    );
}

/// An absolute path as a result names it.
fn named(path: &Path) -> String {
    let path = roomkit_tools_core::WorkspaceRoot::plain(path)
        .display()
        .to_string();
    path.replace(std::path::MAIN_SEPARATOR, "/")
}

fn invalid<T: std::fmt::Debug>(result: &Result<T, ToolError>, what: &str) {
    assert!(
        matches!(result, Err(ToolError::InvalidInput(_))),
        "{what}: {result:?}"
    );
}

async fn moved(tool: &MoveTool, source: &str, destination: &str) -> Result<MoveResult, ToolError> {
    let input = MoveInput::new(source, destination);
    Ok(tool.r#move(input, &CancellationToken::new()).await?.data)
}

async fn copied(tool: &CopyTool, source: &str, destination: &str) -> Result<CopyResult, ToolError> {
    let input = CopyInput::new(source, destination);
    Ok(tool.copy(input, &CancellationToken::new()).await?.data)
}

async fn made(tool: &MakeDirectoryTool, path: &str) -> Result<MakeDirectoryResult, ToolError> {
    let input = MakeDirectoryInput::new(path);
    Ok(tool
        .make_directory(input, &CancellationToken::new())
        .await?
        .data)
}

#[test]
fn definitions_say_nothing_is_overwritten_and_to_act_on_what_was_agreed() {
    for (definition, name) in [
        (MoveTool::definition(), "move"),
        (CopyTool::definition(), "copy"),
        (MakeDirectoryTool::definition(), "make_directory"),
        (TrashTool::definition(), "trash"),
    ] {
        assert_eq!(definition.name, name);
        assert!(
            definition.description.contains("othing is overwritten"),
            "{name}: {}",
            definition.description
        );
        assert!(
            definition
                .description
                .contains("the person asked for or agreed to"),
            "{name}: {}",
            definition.description
        );
        assert_eq!(
            definition.input_schema["additionalProperties"],
            serde_json::Value::Bool(false),
            "{name}"
        );
    }
    assert!(
        TrashTool::definition()
            .description
            .contains("nothing is deleted permanently")
    );
}

#[tokio::test]
async fn a_downloaded_file_is_filed_under_new_directories_and_reported() {
    let (_directory, base) = downloads();
    let tool = MoveTool::new(&base).await.unwrap();
    let output = tool
        .r#move(
            MoveInput::new("Downloads/report.pdf", "Documents/pdf/2026/report.pdf"),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        output.data,
        MoveResult {
            source: "Downloads/report.pdf".into(),
            destination: "Documents/pdf/2026/report.pdf".into(),
            kind: PathKind::File,
            created_directories: vec!["Documents/pdf".into(), "Documents/pdf/2026".into()],
        }
    );
    assert_eq!(
        output.text,
        "move \"Downloads/report.pdf\" to \"Documents/pdf/2026/report.pdf\": file, created_directories=[\"Documents/pdf\", \"Documents/pdf/2026\"]\n"
    );
    assert_eq!(names(&base.join("Downloads")), Vec::<String>::new());
    assert_eq!(
        std::fs::read_to_string(base.join("Documents/pdf/2026/report.pdf")).unwrap(),
        "%PDF-1.7 report"
    );
    // A rename in place, and a directory with what it holds.
    let renamed = moved(
        &tool,
        "Documents/pdf/2026/report.pdf",
        "Documents/pdf/2026/q3.pdf",
    )
    .await
    .unwrap();
    assert_eq!(renamed.created_directories, Vec::<String>::new());
    let directory = moved(
        &tool,
        "Documents/pdf/",
        &base.join("Archive").display().to_string(),
    )
    .await
    .unwrap();
    assert_eq!(
        (directory.source.as_str(), directory.destination.as_str()),
        ("Documents/pdf", "Archive")
    );
    assert_eq!(directory.kind, PathKind::Directory);
    assert_eq!(names(&base.join("Archive/2026")), ["q3.pdf"]);
}

/// On a filesystem that ignores case, the destination names the source
/// itself: the move changes the case of its name. No tool does on Windows.
#[cfg(unix)]
#[tokio::test]
async fn a_name_can_change_only_in_case() {
    let (_directory, base) = downloads();
    let tool = MoveTool::new(&base).await.unwrap();
    moved(&tool, "Downloads/report.pdf", "Downloads/Report.PDF")
        .await
        .unwrap();
    assert_eq!(names(&base.join("Downloads")), ["Report.PDF"]);
}

#[tokio::test]
async fn an_existing_destination_is_never_replaced() {
    let (_directory, base) = downloads();
    std::fs::write(base.join("Documents/report.pdf"), "older").unwrap();
    std::fs::create_dir(base.join("Documents/pdf")).unwrap();
    let move_tool = MoveTool::new(&base).await.unwrap();
    let copy_tool = CopyTool::new(&base).await.unwrap();
    for destination in [
        "Documents/report.pdf",
        "Documents/pdf",
        "Downloads/report.pdf",
    ] {
        let result = moved(&move_tool, "Downloads/report.pdf", destination).await;
        assert!(
            matches!(&result, Err(ToolError::AccessRefused(message)) if message.contains("nothing is overwritten")),
            "{destination}: {result:?}"
        );
        refused(
            &copied(&copy_tool, "Downloads/report.pdf", destination).await,
            destination,
        );
        refused(
            &copied(&copy_tool, "Documents/pdf", destination).await,
            destination,
        );
    }
    assert_eq!(
        std::fs::read_to_string(base.join("Documents/report.pdf")).unwrap(),
        "older"
    );
    assert_eq!(names(&base.join("Documents/pdf")), Vec::<String>::new());
    assert_eq!(names(&base.join("Documents")), ["pdf", "report.pdf"]);
}

#[tokio::test]
async fn roots_spellings_and_directories_into_themselves_are_refused() {
    let (_directory, base) = downloads();
    std::fs::create_dir_all(base.join("Documents/pdf")).unwrap();
    let move_tool = MoveTool::new(&base).await.unwrap();
    let copy_tool = CopyTool::new(&base).await.unwrap();
    let root = base.display().to_string();
    for source in [".", "./", "Documents/..", root.as_str()] {
        refused(&moved(&move_tool, source, "elsewhere").await, source);
        refused(&copied(&copy_tool, source, "elsewhere").await, source);
    }
    for destination in [
        "Documents/inner",
        "Documents/pdf/inner",
        "Documents/pdf/a/b",
    ] {
        invalid(
            &moved(&move_tool, "Documents", destination).await,
            destination,
        );
        invalid(
            &copied(&copy_tool, "Documents", destination).await,
            destination,
        );
    }
    // The destination is the new full path: a directory to go into is no
    // destination, and neither is a path ending in `.` or `..`.
    for destination in ["Documents/", "Documents/pdf/.", "Documents/.."] {
        // There, the path is resolved first: a directory is already there.
        if cfg!(windows) {
            let result = moved(&move_tool, "Downloads/report.pdf", destination).await;
            assert!(result.is_err(), "{destination}: {result:?}");
            continue;
        }
        invalid(
            &moved(&move_tool, "Downloads/report.pdf", destination).await,
            destination,
        );
        invalid(
            &copied(&copy_tool, "Downloads/report.pdf", destination).await,
            destination,
        );
    }
    for source in ["Downloads/missing.pdf", "Missing/report.pdf"] {
        let result = moved(&move_tool, source, "Documents/report.pdf").await;
        assert!(
            matches!(&result, Err(ToolError::InvalidInput(message))
                if *message == format!("no such file or directory: {source}")),
            "{source}: {result:?}"
        );
        invalid(
            &copied(&copy_tool, source, "Documents/report.pdf").await,
            source,
        );
    }
    assert_eq!(names(&base), ["Documents", "Downloads"]);
    assert_eq!(names(&base.join("Documents")), ["pdf"]);
    assert_eq!(names(&base.join("Downloads")), ["report.pdf"]);
}

#[cfg(unix)]
#[tokio::test]
async fn symbolic_links_are_neither_moved_nor_copied_nor_followed() {
    let (_directory, base) = downloads();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "outside").unwrap();
    std::os::unix::fs::symlink(base.join("Downloads/report.pdf"), base.join("link.pdf")).unwrap();
    std::os::unix::fs::symlink(outside.path(), base.join("away")).unwrap();
    std::fs::create_dir(base.join("album")).unwrap();
    std::fs::write(base.join("album/cover.jpg"), "jpeg").unwrap();
    std::os::unix::fs::symlink("cover.jpg", base.join("album/front.jpg")).unwrap();
    let move_tool = MoveTool::new(&base).await.unwrap();
    let copy_tool = CopyTool::new(&base).await.unwrap();
    for source in ["link.pdf", "away"] {
        refused(&moved(&move_tool, source, "Documents/x").await, source);
        refused(&copied(&copy_tool, source, "Documents/x").await, source);
    }
    for path in ["away/secret.txt", "away/missing.txt"] {
        refused(&moved(&move_tool, path, "Documents/x").await, path);
        refused(&copied(&copy_tool, path, "Documents/x").await, path);
        refused(&moved(&move_tool, "Downloads/report.pdf", path).await, path);
        refused(
            &copied(&copy_tool, "Downloads/report.pdf", path).await,
            path,
        );
    }
    let result = copied(&copy_tool, "album", "Documents/album").await;
    assert!(
        matches!(&result, Err(ToolError::UnsupportedResource(message)) if message.contains("album/front.jpg")),
        "{result:?}"
    );
    assert_eq!(names(&base.join("Documents")), Vec::<String>::new());
    assert_eq!(names(outside.path()), ["secret.txt"]);
    assert!(base.join("link.pdf").symlink_metadata().is_ok());
}

#[tokio::test]
async fn a_copy_takes_files_and_directories_whole_and_leaves_the_source() {
    let (_directory, base) = downloads();
    std::fs::create_dir_all(base.join("album/2026/empty")).unwrap();
    std::fs::write(base.join("album/2026/beach.jpg"), [0xff, 0xd8, 0xff]).unwrap();
    std::fs::write(base.join("album/list.txt"), "beach\n").unwrap();
    let tool = CopyTool::new(&base).await.unwrap();
    let output = tool
        .copy(
            CopyInput::new("album", "Documents/backup/album"),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        output.data,
        CopyResult {
            source: "album".into(),
            destination: "Documents/backup/album".into(),
            kind: PathKind::Directory,
            files: 2,
            directories: 3,
            bytes: 9,
            created_directories: vec!["Documents/backup".into()],
        }
    );
    assert_eq!(
        output.text,
        "copy \"album\" to \"Documents/backup/album\": directory, files=2, directories=3, bytes=9, created_directories=[\"Documents/backup\"]\n"
    );
    assert_eq!(names(&base.join("Documents/backup")), ["album"]);
    assert_eq!(
        names(&base.join("Documents/backup/album")),
        ["2026", "list.txt"]
    );
    assert_eq!(
        names(&base.join("Documents/backup/album/2026")),
        ["beach.jpg", "empty"]
    );
    assert_eq!(
        std::fs::read(base.join("Documents/backup/album/2026/beach.jpg")).unwrap(),
        [0xff, 0xd8, 0xff]
    );
    assert_eq!(names(&base.join("album/2026")), ["beach.jpg", "empty"]);
    let file = copied(&tool, "Downloads/report.pdf", "Documents/report copy.pdf")
        .await
        .unwrap();
    assert_eq!(
        (file.kind, file.files, file.directories, file.bytes),
        (PathKind::File, 1, 0, 15)
    );
    assert_eq!(
        std::fs::read_to_string(base.join("Documents/report copy.pdf")).unwrap(),
        "%PDF-1.7 report"
    );
    assert!(base.join("Downloads/report.pdf").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_copied_file_keeps_its_permission_bits_and_modification_time() {
    use std::os::unix::fs::PermissionsExt;
    let (_directory, base) = downloads();
    let source = base.join("Downloads/report.pdf");
    std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o640)).unwrap();
    let modified =
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    std::fs::File::options()
        .write(true)
        .open(&source)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let tool = CopyTool::new(&base).await.unwrap();
    copied(&tool, "Downloads/report.pdf", "Documents/report.pdf")
        .await
        .unwrap();
    let copy = std::fs::metadata(base.join("Documents/report.pdf")).unwrap();
    assert_eq!(copy.permissions().mode() & 0o777, 0o640);
    assert_eq!(copy.modified().unwrap(), modified);
}

#[tokio::test]
async fn a_copy_past_a_bound_or_cancelled_writes_nothing() {
    let (_directory, base) = downloads();
    std::fs::create_dir_all(base.join("album/2026")).unwrap();
    std::fs::write(base.join("album/2026/beach.jpg"), "0123456789").unwrap();
    std::fs::write(base.join("album/list.txt"), "beach\n").unwrap();
    let workspace = Workspace::new(&base).await.unwrap();
    for (limits, words) in [
        (
            CopyLimits {
                max_entries: 3,
                ..CopyLimits::default()
            },
            "max_entries (3)",
        ),
        (
            CopyLimits {
                max_total_bytes: 15,
                ..CopyLimits::default()
            },
            "max_total_bytes (15)",
        ),
    ] {
        let tool = CopyTool::from_workspace(workspace.clone())
            .with_limits(limits)
            .unwrap();
        let result = copied(&tool, "album", "Documents/new/album").await;
        assert!(
            matches!(&result, Err(ToolError::LimitExceeded(message)) if message.contains(words)),
            "{result:?}"
        );
    }
    let tool = CopyTool::from_workspace(workspace.clone());
    let cancel = CancellationToken::new();
    cancel.cancel();
    let result = tool
        .copy(CopyInput::new("album", "Documents/new/album"), &cancel)
        .await;
    assert!(matches!(result, Err(ToolError::Cancelled)), "{result:?}");
    assert_eq!(names(&base.join("Documents")), Vec::<String>::new());
    for limits in [
        CopyLimits {
            max_entries: 0,
            ..CopyLimits::default()
        },
        CopyLimits {
            max_total_bytes: 0,
            ..CopyLimits::default()
        },
    ] {
        invalid(
            &CopyTool::from_workspace(workspace.clone()).with_limits(limits),
            "zero bound",
        );
    }
    invalid(
        &MoveTool::from_workspace(workspace).with_limits(MoveLimits {
            max_entries: 0,
            ..MoveLimits::default()
        }),
        "zero bound",
    );
}

#[tokio::test]
async fn a_directory_is_made_with_its_parents_once() {
    let (_directory, base) = downloads();
    let tool = MakeDirectoryTool::new(&base).await.unwrap();
    let output = tool
        .make_directory(
            MakeDirectoryInput::new("Documents/pdf/2026/"),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        output.data,
        MakeDirectoryResult {
            path: "Documents/pdf/2026".into(),
            created: true,
            created_directories: vec!["Documents/pdf".into(), "Documents/pdf/2026".into()],
        }
    );
    assert_eq!(
        output.text,
        "make_directory \"Documents/pdf/2026\": created=true, created_directories=[\"Documents/pdf\", \"Documents/pdf/2026\"]\n"
    );
    for (path, shown) in [
        ("Documents/pdf/2026", "Documents/pdf/2026"),
        ("Documents", "Documents"),
        (".", "."),
        ("Documents/pdf/2026/..", "Documents/pdf"),
    ] {
        assert_eq!(
            made(&tool, path).await.unwrap(),
            MakeDirectoryResult {
                path: shown.into(),
                created: false,
                created_directories: Vec::new(),
            },
            "{path}"
        );
    }
    let result = made(&tool, "Downloads/report.pdf").await;
    assert!(
        matches!(&result, Err(ToolError::AccessRefused(message)) if message.contains("nothing is overwritten")),
        "{result:?}"
    );
    let result = made(&tool, "Downloads/report.pdf/inner").await;
    assert!(
        matches!(result, Err(ToolError::UnsupportedResource(_))),
        "below a file: {result:?}"
    );
    refused(&made(&tool, "../outside").await, "../outside");
    assert_eq!(
        std::fs::read_to_string(base.join("Downloads/report.pdf")).unwrap(),
        "%PDF-1.7 report"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_to_a_directory_inside_is_one_already_there() {
    let (_directory, base) = downloads();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(base.join("Documents"), base.join("docs")).unwrap();
    std::os::unix::fs::symlink(outside.path(), base.join("away")).unwrap();
    std::os::unix::fs::symlink(base.join("Downloads/report.pdf"), base.join("file")).unwrap();
    let tool = MakeDirectoryTool::new(&base).await.unwrap();
    assert!(!made(&tool, "docs").await.unwrap().created);
    for path in ["away", "file"] {
        refused(&made(&tool, path).await, path);
    }
    refused(&made(&tool, "away/inner").await, "away/inner");
    assert_eq!(names(outside.path()), Vec::<String>::new());
}

/// The tools take the workspace's scope: an added root is reached by its
/// spelling and reported by its canonical path; an excluded directory, and
/// what holds one, stay where they are.
#[tokio::test]
async fn added_roots_and_excluded_directories_bound_every_tool() {
    let tree = tempfile::tempdir().unwrap();
    let tree = tree.path().canonicalize().unwrap();
    let (project, downloads, private) = (
        tree.join("project"),
        tree.join("downloads"),
        tree.join("project/work/private"),
    );
    for directory in [&project, &downloads, &private] {
        std::fs::create_dir_all(directory).unwrap();
    }
    std::fs::write(downloads.join("report.pdf"), "%PDF-1.7").unwrap();
    std::fs::write(private.join("key"), "secret").unwrap();
    let workspace = Workspace::new(&project).await.unwrap().scoped(
        &[(downloads.clone(), downloads.clone())],
        std::slice::from_ref(&private),
    );
    let move_tool = MoveTool::from_workspace(workspace.clone());
    let copy_tool = CopyTool::from_workspace(workspace.clone());
    let make = MakeDirectoryTool::from_workspace(workspace);
    let report = named(&downloads.join("report.pdf"));
    let filed = moved(&move_tool, &report, "Documents/report.pdf")
        .await
        .unwrap();
    assert_eq!(filed.source, report);
    assert_eq!(filed.destination, "Documents/report.pdf");
    let back = copied(&copy_tool, "Documents/report.pdf", &report)
        .await
        .unwrap();
    assert_eq!(back.destination, report);
    let downloads_root = downloads.display().to_string();
    for (source, what) in [
        ("work/private", "an excluded directory"),
        ("work/private/key", "an entry of one"),
        ("work", "a directory holding one"),
        (downloads_root.as_str(), "an added root"),
    ] {
        refused(&moved(&move_tool, source, "elsewhere").await, what);
        refused(&copied(&copy_tool, source, "elsewhere").await, what);
    }
    for destination in ["work/private/report.pdf", "work/private/new/report.pdf"] {
        refused(
            &copied(&copy_tool, "Documents/report.pdf", destination).await,
            destination,
        );
        refused(
            &moved(&move_tool, "Documents/report.pdf", destination).await,
            destination,
        );
        refused(&made(&make, destination).await, destination);
    }
    let outside = tree.join("outside").display().to_string();
    refused(&made(&make, &outside).await, "outside");
    refused(
        &moved(&move_tool, "Documents/report.pdf", &outside).await,
        "outside",
    );
    assert_eq!(names(&private), ["key"]);
    assert!(!tree.join("outside").exists());
    assert_eq!(names(&project), ["Documents", "work"]);
}

/// Tools built from one workspace serialize their calls: of two moves of
/// one file, one moves it and the other finds it gone.
#[tokio::test]
async fn moves_sharing_a_workspace_serialize() {
    let (_directory, base) = downloads();
    let workspace = Workspace::new(&base).await.unwrap();
    let first = MoveTool::from_workspace(workspace.clone());
    let second = MoveTool::from_workspace(workspace);
    let (a, b) = tokio::join!(
        moved(&first, "Downloads/report.pdf", "Documents/a.pdf"),
        moved(&second, "Downloads/report.pdf", "Documents/b.pdf"),
    );
    assert_eq!(
        usize::from(a.is_ok()) + usize::from(b.is_ok()),
        1,
        "{a:?} {b:?}"
    );
    invalid(if a.is_ok() { &b } else { &a }, "the second move");
    assert_eq!(names(&base.join("Documents")).len(), 1);
}

#[tokio::test]
async fn a_readable_source_is_never_a_writable_destination()
-> Result<(), Box<dyn std::error::Error>> {
    let (_root, base) = downloads();
    let writable = Workspace::new(base.join("Documents")).await?;
    let extra = base.join("Downloads");
    let readable = writable.scoped(&[(extra.clone(), extra.clone())], &[]);
    let copy = CopyTool::from_workspace(writable).with_source_workspace(&readable);
    let cancel = CancellationToken::new();
    copy.copy(
        CopyInput::new(extra.join("report.pdf").display().to_string(), "here"),
        &cancel,
    )
    .await?;
    assert_eq!(
        std::fs::read_to_string(base.join("Documents/here"))?,
        "%PDF-1.7 report"
    );
    let bad = CopyInput::new("here", extra.join("new").display().to_string());
    assert!(copy.copy(bad, &cancel).await.is_err());
    assert!(!extra.join("new").exists());
    Ok(())
}
