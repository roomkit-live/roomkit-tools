use std::path::Path;

use roomkit_tools_core::{Definition, Output, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::entries::{self, Bounds, Entry, NewPath};
use crate::paths::Root;
use crate::{PathKind, Workspace, mutation};

const MOVED: &str = "moved";

/// A file or directory to move or rename.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveInput {
    /// File or directory in the workspace.
    pub source: String,
    /// Its new full path, ending with its name, which must not exist.
    pub destination: String,
}

impl MoveInput {
    /// Move `source` to `destination`, its new full path.
    pub fn new(source: impl Into<String>, destination: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            destination: destination.into(),
        }
    }
}

/// Host-owned bounds of a move across filesystems, which copies the entry
/// and then removes it. A rename within a filesystem has no bound.
#[derive(Clone, Copy, Debug)]
pub struct MoveLimits {
    /// Maximum files and directories copied, the moved directory included.
    /// Default: 10,000.
    pub max_entries: usize,
    /// Maximum bytes of all files copied together. Default: 1 GiB.
    pub max_total_bytes: usize,
}

impl Default for MoveLimits {
    fn default() -> Self {
        Self {
            max_entries: 10_000,
            max_total_bytes: 1024 * 1024 * 1024,
        }
    }
}

/// A completed move.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct MoveResult {
    /// Workspace-relative path the entry had.
    pub source: String,
    /// Workspace-relative path it has now, usable by `read` or `list`.
    pub destination: String,
    /// Whether a file or a directory moved.
    pub kind: PathKind,
    /// Workspace-relative directories created by this call, outermost first.
    pub created_directories: Vec<String>,
}

/// Move or rename files and directories beneath an explicit root, never
/// replacing an existing entry.
#[derive(Clone, Debug)]
pub struct MoveTool {
    workspace: Workspace,
    limits: MoveLimits,
}

impl MoveTool {
    /// Construct a tool with its own mutation serialization scope.
    ///
    /// # Errors
    /// Returns invalid input or I/O for an invalid root.
    pub async fn new(root: impl AsRef<Path>) -> Result<Self, ToolError> {
        Ok(Self::from_workspace(Workspace::new(root).await?))
    }

    /// Share serialization with other tools using clones of this workspace.
    pub fn from_workspace(workspace: Workspace) -> Self {
        Self {
            workspace,
            limits: MoveLimits::default(),
        }
    }

    /// Set the positive host-owned bounds of a move across filesystems.
    ///
    /// # Errors
    /// Returns invalid input for a zero or unrepresentable bound.
    pub fn with_limits(mut self, limits: MoveLimits) -> Result<Self, ToolError> {
        Bounds::new(limits.max_entries, limits.max_total_bytes)?;
        self.limits = limits;
        Ok(self)
    }

    /// Definition derived from the executed input and result types.
    pub fn definition() -> Definition {
        Definition::new::<MoveInput, MoveResult>(
            "move",
            "Move or rename a file or directory: destination is its new full path, ending with its name. Nothing is overwritten: an existing destination is refused. Missing parent directories are created. Move only what the person asked for or agreed to.",
        )
    }

    /// Move an entry, renaming it within a filesystem.
    ///
    /// Across filesystems, the entry is copied beside its destination within
    /// the limits, put in place, and only then removed from its source; a
    /// copy that fails or is cancelled is removed and the source is left as
    /// it was. Once the copy is in place, the call finishes removing the
    /// source even if cancelled, and a failure to remove it is reported with
    /// the copy complete at the destination. A symbolic link anywhere in a
    /// directory moved across filesystems is refused before anything is
    /// copied. Created parents can remain if the move then fails.
    ///
    /// # Errors
    /// Returns invalid input, root/symlink/boundary/existing-destination
    /// refusal, limits of a copy across filesystems, I/O failure or
    /// cancellation before the commit.
    pub async fn r#move(
        &self,
        input: MoveInput,
        cancel: &CancellationToken,
    ) -> Result<Output<MoveResult>, ToolError> {
        let bounds = Bounds::new(self.limits.max_entries, self.limits.max_total_bytes)?;
        self.workspace
            .run(cancel, move |root, cancel| {
                apply(root, &input, bounds, cancel, &entries::rename_new)
            })
            .await
    }
}

/// Check and move one entry under the workspace lock, `rename` putting it
/// at its destination unless that is on another filesystem; blocking.
fn apply(
    root: &Root,
    input: &MoveInput,
    bounds: Bounds,
    cancel: &CancellationToken,
    rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<Output<MoveResult>, ToolError> {
    let entry = entries::existing(root, &input.source, MOVED)?;
    let target = entries::new_path(root, &input.destination)?;
    let recase = entries::same_entry_in_another_case(&entry.path, &target.path);
    if !recase && entries::occupied(&target.path)? {
        return Err(entries::refuse_occupied(&target.relative));
    }
    entries::refuse_inside(&entry, &target.path, MOVED)?;
    mutation::check_cancel(cancel)?;
    let created_directories = mutation::create_parents(root, &target.parents, cancel)?;
    mutation::check_cancel(cancel)?;
    let renamed = if recase {
        std::fs::rename(&entry.path, &target.path)
    } else {
        rename(&entry.path, &target.path)
    };
    match renamed {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(entries::refuse_occupied(&target.relative));
        }
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            across(root, &entry, &target, bounds, cancel)?;
        }
        Err(error) => return Err(mutation::io("move the entry", error)),
    }
    Ok(render(MoveResult {
        source: entry.relative,
        destination: target.relative,
        kind: entry.kind,
        created_directories,
    }))
}

/// Move an entry to another filesystem: copy, commit, then remove the source.
fn across(
    root: &Root,
    entry: &Entry,
    target: &NewPath,
    bounds: Bounds,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    entries::survey(root, entry, bounds, cancel)?;
    let parent = target
        .path
        .parent()
        .ok_or_else(|| ToolError::InvalidInput("destination must have a parent".into()))?;
    let copied = entries::stage_copy(root, entry, parent, bounds, cancel)?;
    entries::commit_copy(copied.staged, &target.path, &target.relative)?;
    entries::remove_sources(&copied.sources)
}

fn render(data: MoveResult) -> Output<MoveResult> {
    let directories = if data.created_directories.is_empty() {
        String::new()
    } else {
        format!(", created_directories={:?}", data.created_directories)
    };
    let text = format!(
        "move {:?} to {:?}: {}{directories}\n",
        data.source, data.destination, data.kind
    );
    Output::new(data, text)
}

#[cfg(test)]
mod tests {
    //! A move across filesystems, on one filesystem: the first rename
    //! answers as `rename(2)` does between two, so the move copies.

    use std::io;

    use super::*;

    fn crosses(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::ErrorKind::CrossesDevices.into())
    }

    fn bounds(entries: usize, bytes: usize) -> Bounds {
        Bounds::new(entries, bytes).unwrap()
    }

    /// The names in `directory`, sorted, hidden staging included.
    fn names(directory: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    async fn root(path: &Path) -> Root {
        Root::new(path).await.unwrap()
    }

    #[tokio::test]
    async fn a_file_is_copied_synced_and_then_removed_from_its_source() {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path();
        std::fs::create_dir(base.join("Downloads")).unwrap();
        std::fs::write(base.join("Downloads/report.pdf"), "%PDF-1.7 report").unwrap();
        let modified =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::options()
            .write(true)
            .open(base.join("Downloads/report.pdf"))
            .unwrap()
            .set_modified(modified)
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                base.join("Downloads/report.pdf"),
                std::fs::Permissions::from_mode(0o640),
            )
            .unwrap();
        }
        let input = MoveInput::new("Downloads/report.pdf", "Documents/pdf/report.pdf");
        let token = CancellationToken::new();
        let output = apply(&root(base).await, &input, bounds(10, 100), &token, &crosses).unwrap();
        assert_eq!(
            output.data,
            MoveResult {
                source: "Downloads/report.pdf".into(),
                destination: "Documents/pdf/report.pdf".into(),
                kind: PathKind::File,
                created_directories: vec!["Documents".into(), "Documents/pdf".into()],
            }
        );
        let moved = base.join("Documents/pdf/report.pdf");
        assert_eq!(std::fs::read_to_string(&moved).unwrap(), "%PDF-1.7 report");
        assert_eq!(
            std::fs::metadata(&moved).unwrap().modified().unwrap(),
            modified
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&moved).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o640);
        }
        assert_eq!(names(&base.join("Downloads")), Vec::<String>::new());
        assert_eq!(names(&base.join("Documents/pdf")), ["report.pdf"]);
    }

    #[tokio::test]
    async fn a_directory_is_copied_whole_before_its_source_is_removed() {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path();
        std::fs::create_dir_all(base.join("photos/2026/empty")).unwrap();
        std::fs::write(base.join("photos/2026/beach.jpg"), [0xff, 0xd8, 0x00]).unwrap();
        std::fs::write(base.join("photos/list.txt"), "beach\n").unwrap();
        let input = MoveInput::new("photos/", "archive");
        let token = CancellationToken::new();
        let output = apply(&root(base).await, &input, bounds(10, 100), &token, &crosses).unwrap();
        assert_eq!(output.data.source, "photos");
        assert_eq!(output.data.kind, PathKind::Directory);
        assert_eq!(output.text, "move \"photos\" to \"archive\": directory\n");
        assert!(!base.join("photos").exists());
        assert_eq!(names(base), ["archive"]);
        assert_eq!(names(&base.join("archive")), ["2026", "list.txt"]);
        assert_eq!(names(&base.join("archive/2026")), ["beach.jpg", "empty"]);
        assert_eq!(
            std::fs::read(base.join("archive/2026/beach.jpg")).unwrap(),
            [0xff, 0xd8, 0x00]
        );
    }

    /// Past a bound, through a symbolic link, or cancelled during the copy,
    /// the source stays whole and no staged copy remains.
    #[tokio::test]
    async fn a_refused_or_cancelled_copy_leaves_the_source_and_no_staged_copy() {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path();
        std::fs::create_dir_all(base.join("photos/2026")).unwrap();
        std::fs::create_dir(base.join("archive")).unwrap();
        std::fs::write(base.join("photos/2026/beach.jpg"), "0123456789").unwrap();
        std::fs::write(base.join("photos/list.txt"), "beach\n").unwrap();
        let root = root(base).await;
        let input = MoveInput::new("photos", "archive/photos");
        let token = CancellationToken::new();
        for (bounds, words) in [
            (bounds(3, 100), "max_entries (3)"),
            (bounds(10, 12), "max_total_bytes (12)"),
        ] {
            let result = apply(&root, &input, bounds, &token, &crosses);
            assert!(
                matches!(&result, Err(ToolError::LimitExceeded(message)) if message.contains(words)),
                "{result:?}"
            );
        }
        let cancelling = |_: &Path, _: &Path| {
            token.cancel();
            crosses(Path::new(""), Path::new(""))
        };
        let result = apply(&root, &input, bounds(10, 100), &token, &cancelling);
        assert!(matches!(result, Err(ToolError::Cancelled)), "{result:?}");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("list.txt", base.join("photos/link")).unwrap();
            let token = CancellationToken::new();
            let result = apply(&root, &input, bounds(10, 100), &token, &crosses);
            assert!(
                matches!(&result, Err(ToolError::UnsupportedResource(message)) if message.contains("photos/link")),
                "{result:?}"
            );
        }
        assert_eq!(names(&base.join("archive")), Vec::<String>::new());
        assert_eq!(
            std::fs::read_to_string(base.join("photos/2026/beach.jpg")).unwrap(),
            "0123456789"
        );
        assert!(base.join("photos/list.txt").exists());
    }

    /// The source is removed entry by entry, as copied: an entry added to it
    /// meanwhile is never removed uncopied, and the failure says so.
    #[tokio::test]
    async fn an_entry_added_to_the_source_during_the_copy_is_not_removed() {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path();
        std::fs::create_dir(base.join("inbox")).unwrap();
        std::fs::write(base.join("inbox/first.txt"), "first").unwrap();
        let root = root(base).await;
        let entry = entries::existing(&root, "inbox", MOVED).unwrap();
        let token = CancellationToken::new();
        let copied = entries::stage_copy(&root, &entry, base, bounds(10, 100), &token).unwrap();
        std::fs::write(base.join("inbox/late.txt"), "late").unwrap();
        entries::commit_copy(copied.staged, &base.join("moved"), "moved").unwrap();
        let result = entries::remove_sources(&copied.sources);
        assert!(
            matches!(&result, Err(error @ ToolError::Io { .. })
                if error.to_string() == "Unable to remove the source, already copied to the destination"),
            "{result:?}"
        );
        assert_eq!(names(&base.join("inbox")), ["late.txt"]);
        assert_eq!(names(&base.join("moved")), ["first.txt"]);
    }
}
