use std::fmt;
use std::path::Path;

use roomkit_tools_core::{Definition, Output, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::paths::Root;
use crate::{PathKind, Workspace, entries, mutation};

const TRASHED: &str = "put in the trash";
const PUT: &str = "put the entry in the trash";

/// A file or directory to put in the trash.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrashInput {
    /// File or directory in the workspace.
    pub path: String,
}

impl TrashInput {
    /// Put `path` in the trash.
    pub fn new(path: impl Into<String>) -> Self {
        Self { path: path.into() }
    }
}

/// An entry now in the system's trash.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct TrashResult {
    /// Workspace-relative path the entry had.
    pub path: String,
    /// Whether a file or a directory went to the trash.
    pub kind: PathKind,
}

/// Put files and directories in the system's trash beneath an explicit
/// root, never deleting them.
///
/// The trash is the macOS Trash (through the file manager service, which
/// asks no permission; Finder's Put Back may not be offered), the
/// freedesktop.org trash on Linux and other Unix desktops, and the Recycle
/// Bin on Windows. Where the system has no trash this tool can use, or an
/// entry cannot go to it, the call fails and nothing is deleted.
#[derive(Clone, Debug)]
pub struct TrashTool {
    workspace: Workspace,
    bin: Bin,
}

impl TrashTool {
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
            bin: Bin::System,
        }
    }

    /// Definition derived from the executed input and result types.
    pub fn definition() -> Definition {
        Definition::new::<TrashInput, TrashResult>(
            "trash",
            "Put a file or directory in the system trash, from which the person can restore it; nothing is deleted permanently and nothing is overwritten. Trash only what the person asked for or agreed to.",
        )
    }

    /// Put an entry in the trash.
    ///
    /// Dropping the future requests cancellation; once the system call has
    /// started, it finishes and the waiting caller gets its result.
    ///
    /// # Errors
    /// Returns invalid input, root/symlink/boundary refusal, unsupported
    /// resource where the system has no usable trash, I/O failure when the
    /// system refuses the entry, or cancellation before the system call.
    pub async fn trash(
        &self,
        input: TrashInput,
        cancel: &CancellationToken,
    ) -> Result<Output<TrashResult>, ToolError> {
        let bin = self.bin.clone();
        self.workspace
            .run(cancel, move |root, cancel| {
                apply(root, &input, &bin, cancel)
            })
            .await
    }
}

/// Check one entry and hand it to the bin under the workspace lock; blocking.
fn apply(
    root: &Root,
    input: &TrashInput,
    bin: &Bin,
    cancel: &CancellationToken,
) -> Result<Output<TrashResult>, ToolError> {
    let entry = entries::existing(root, &input.path, TRASHED)?;
    mutation::check_cancel(cancel)?;
    bin.put(&entry.path)?;
    let data = TrashResult {
        path: entry.relative,
        kind: entry.kind,
    };
    let text = format!("trash {:?}: {} moved to the trash\n", data.path, data.kind);
    Ok(Output::new(data, text))
}

/// Where the tool puts an entry: the system's trash or, in this crate's own
/// tests, a stand-in, so that no test ever fills the developer's trash.
#[derive(Clone)]
enum Bin {
    System,
    #[cfg(test)]
    Stand(std::sync::Arc<Stand>),
}

/// A test's stand-in for the system's trash.
#[cfg(test)]
type Stand = dyn Fn(&Path) -> std::io::Result<()> + Send + Sync;

impl fmt::Debug for Bin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::System => "System",
            #[cfg(test)]
            Self::Stand(_) => "Stand",
        })
    }
}

impl Bin {
    fn put(&self, path: &Path) -> Result<(), ToolError> {
        match self {
            Self::System => system::put(path),
            #[cfg(test)]
            Self::Stand(put) => put(path).map_err(|error| mutation::io(PUT, error)),
        }
    }
}

#[cfg(any(
    windows,
    target_os = "macos",
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
mod system {
    use std::path::Path;

    use roomkit_tools_core::ToolError;

    use super::PUT;
    use crate::mutation;

    /// Put `path`, an absolute path, in the system's trash.
    pub(super) fn put(path: &Path) -> Result<(), ToolError> {
        failed(delete(path))
    }

    fn failed(result: Result<(), trash::Error>) -> Result<(), ToolError> {
        result.map_err(|error| mutation::io(PUT, std::io::Error::other(error)))
    }

    /// The file manager service: no Apple Event to Finder, so no permission
    /// for the host to ask and no sound.
    #[cfg(target_os = "macos")]
    fn delete(path: &Path) -> Result<(), trash::Error> {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut context = trash::TrashContext::default();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete(path)
    }

    /// On a thread of its own, whose COM apartment ends with it, so that no
    /// worker thread the host shares keeps the one the trash call enters.
    #[cfg(windows)]
    fn delete(path: &Path) -> Result<(), trash::Error> {
        std::thread::scope(|scope| scope.spawn(|| trash::delete(path)).join()).unwrap_or_else(
            |_| {
                Err(trash::Error::Unknown {
                    description: "the Recycle Bin call failed".into(),
                })
            },
        )
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn delete(path: &Path) -> Result<(), trash::Error> {
        trash::delete(path)
    }
}

#[cfg(not(any(
    windows,
    target_os = "macos",
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
)))]
mod system {
    use std::path::Path;

    use roomkit_tools_core::ToolError;

    /// No trash this tool can use on this system: refuse, never delete.
    pub(super) fn put(_path: &Path) -> Result<(), ToolError> {
        Err(ToolError::UnsupportedResource(
            "this system has no trash the tool can use; nothing was deleted".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    //! Every call goes to a stand-in bin, a temporary directory: no test puts
    //! anything in the developer's trash.

    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A tool whose bin moves each entry into `bin` and records its path.
    fn tool(workspace: Workspace, bin: &Path) -> (TrashTool, Arc<Mutex<Vec<PathBuf>>>) {
        let received = Arc::new(Mutex::new(Vec::new()));
        let (seen, bin) = (Arc::clone(&received), bin.to_path_buf());
        let put = move |path: &Path| {
            seen.lock().unwrap().push(path.to_path_buf());
            std::fs::rename(path, bin.join(path.file_name().unwrap()))
        };
        let mut tool = TrashTool::from_workspace(workspace);
        tool.bin = Bin::Stand(Arc::new(put));
        (tool, received)
    }

    async fn trash(tool: &TrashTool, path: &str) -> Result<Output<TrashResult>, ToolError> {
        tool.trash(TrashInput::new(path), &CancellationToken::new())
            .await
    }

    #[tokio::test]
    async fn files_and_directories_go_to_the_bin_by_their_resolved_path() {
        let root = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        std::fs::create_dir_all(base.join("Downloads/old/pages")).unwrap();
        std::fs::write(base.join("Downloads/report.pdf"), "%PDF-1.7").unwrap();
        std::fs::write(base.join("Downloads/old/pages/1.txt"), "page").unwrap();
        let (tool, received) = tool(Workspace::new(root.path()).await.unwrap(), bin.path());
        let output = trash(&tool, "Downloads/report.pdf").await.unwrap();
        assert_eq!(
            output.data,
            TrashResult {
                path: "Downloads/report.pdf".into(),
                kind: PathKind::File,
            }
        );
        assert_eq!(
            output.text,
            "trash \"Downloads/report.pdf\": file moved to the trash\n"
        );
        let output = trash(&tool, "./Downloads/old/").await.unwrap();
        assert_eq!(output.data.path, "Downloads/old");
        assert_eq!(output.data.kind, PathKind::Directory);
        assert_eq!(
            *received.lock().unwrap(),
            [
                base.join("Downloads/report.pdf"),
                base.join("Downloads/old")
            ]
        );
        assert!(!base.join("Downloads/report.pdf").exists());
        assert_eq!(
            std::fs::read_to_string(bin.path().join("old/pages/1.txt")).unwrap(),
            "page"
        );
    }

    #[tokio::test]
    async fn roots_outside_paths_and_missing_entries_never_reach_the_bin() {
        let parent = tempfile::tempdir().unwrap();
        let base = parent.path().canonicalize().unwrap();
        let (project, extra, private) = (
            base.join("project"),
            base.join("extra"),
            base.join("project/private"),
        );
        for directory in [&project, &extra, &private, &project.join("sub")] {
            std::fs::create_dir_all(directory).unwrap();
        }
        std::fs::write(base.join("outside.txt"), "outside").unwrap();
        std::fs::write(private.join("key"), "secret").unwrap();
        std::fs::write(extra.join("shared.txt"), "shared").unwrap();
        let bin = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(&project).await.unwrap().scoped(
            &[(extra.clone(), extra.clone())],
            std::slice::from_ref(&private),
        );
        let (tool, received) = tool(workspace, bin.path());
        let refused = [
            ".".to_owned(),
            "sub/..".into(),
            project.display().to_string(),
            extra.display().to_string(),
            format!("{}/", extra.display()),
            "private".into(),
            "private/key".into(),
            "../outside.txt".into(),
            base.join("outside.txt").display().to_string(),
            base.join("missing.txt").display().to_string(),
        ];
        for path in &refused {
            let result = trash(&tool, path).await;
            assert!(
                matches!(result, Err(ToolError::AccessRefused(_))),
                "{path}: {result:?}"
            );
        }
        for path in ["missing.txt", "sub/missing/x"] {
            let result = trash(&tool, path).await;
            assert!(
                matches!(&result, Err(ToolError::InvalidInput(message))
                    if *message == format!("no such file or directory: {path}")),
                "{path}: {result:?}"
            );
        }
        assert_eq!(*received.lock().unwrap(), Vec::<PathBuf>::new());
        assert!(private.join("key").exists());
        assert!(base.join("outside.txt").exists());
        // An entry of an added root is reported by its absolute path.
        let shared = roomkit_tools_core::WorkspaceRoot::plain(&extra.join("shared.txt"));
        let shared = shared.display().to_string().replace('\\', "/");
        assert_eq!(trash(&tool, &shared).await.unwrap().data.path, shared);
        assert_eq!(*received.lock().unwrap(), [extra.join("shared.txt")]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_symbolic_link_or_a_directory_holding_a_boundary_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        std::fs::create_dir_all(base.join("work/private")).unwrap();
        std::fs::write(base.join("notes.txt"), "notes").unwrap();
        std::os::unix::fs::symlink(base.join("notes.txt"), base.join("link")).unwrap();
        std::os::unix::fs::symlink(base.join("missing"), base.join("dangling")).unwrap();
        let bin = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(&base)
            .await
            .unwrap()
            .scoped(&[], &[base.join("work/private")]);
        let (tool, received) = tool(workspace, bin.path());
        for path in ["link", "dangling", "work", "link/"] {
            let result = trash(&tool, path).await;
            assert!(
                matches!(result, Err(ToolError::AccessRefused(_))),
                "{path}: {result:?}"
            );
        }
        assert_eq!(*received.lock().unwrap(), Vec::<PathBuf>::new());
        assert!(base.join("link").symlink_metadata().is_ok());
        assert!(base.join("notes.txt").exists());
    }

    #[tokio::test]
    async fn a_refusal_of_the_system_or_a_cancellation_leaves_the_entry() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("notes.txt"), "notes").unwrap();
        let mut tool = TrashTool::new(root.path()).await.unwrap();
        tool.bin = Bin::Stand(Arc::new(|_: &Path| {
            Err(std::io::Error::other("this volume has no trash"))
        }));
        let result = trash(&tool, "notes.txt").await;
        assert!(
            matches!(&result, Err(error @ ToolError::Io { .. })
                if error.to_string() == "Unable to put the entry in the trash"),
            "{result:?}"
        );
        let cancel = CancellationToken::new();
        cancel.cancel();
        let result = tool.trash(TrashInput::new("notes.txt"), &cancel).await;
        assert!(matches!(result, Err(ToolError::Cancelled)), "{result:?}");
        assert!(root.path().join("notes.txt").exists());
    }
}
