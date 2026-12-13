use std::path::Path;

use roomkit_tools_core::{Definition, Output, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::entries::{self, Bounds};
use crate::paths::Root;
use crate::{PathKind, Workspace, mutation};

const COPIED: &str = "copied";

/// A file or directory to copy.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CopyInput {
    /// File or directory in the workspace.
    pub source: String,
    /// The copy's full path, ending with its name, which must not exist.
    pub destination: String,
}

impl CopyInput {
    /// Copy `source` to `destination`, the copy's full path.
    pub fn new(source: impl Into<String>, destination: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            destination: destination.into(),
        }
    }
}

/// Host-owned bounds of a copy.
#[derive(Clone, Copy, Debug)]
pub struct CopyLimits {
    /// Maximum files and directories copied, the copied directory included.
    /// Default: 10,000.
    pub max_entries: usize,
    /// Maximum bytes of all files copied together. Default: 1 GiB.
    pub max_total_bytes: usize,
}

impl Default for CopyLimits {
    fn default() -> Self {
        Self {
            max_entries: 10_000,
            max_total_bytes: 1024 * 1024 * 1024,
        }
    }
}

/// A completed copy.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct CopyResult {
    /// Workspace-relative path of what was copied.
    pub source: String,
    /// Workspace-relative path of the copy, usable by `read` or `list`.
    pub destination: String,
    /// Whether a file or a directory was copied.
    pub kind: PathKind,
    /// Files copied.
    pub files: usize,
    /// Directories copied, the copied directory included.
    pub directories: usize,
    /// Bytes of the files copied.
    pub bytes: u64,
    /// Workspace-relative directories created by this call, outermost first.
    pub created_directories: Vec<String>,
}

/// Copy files and directories beneath an explicit root, within host bounds,
/// never replacing an existing entry.
#[derive(Clone, Debug)]
pub struct CopyTool {
    workspace: Workspace,
    source: Root,
    limits: CopyLimits,
}

impl CopyTool {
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
            source: workspace.root().clone(),
            workspace,
            limits: CopyLimits::default(),
        }
    }

    /// Resolve and traverse the source in a separate read scope. Destinations
    /// always use the original workspace, which also owns the mutation lock.
    #[must_use]
    pub fn with_source_workspace(mut self, source_workspace: &Workspace) -> Self {
        self.source = source_workspace.root().clone();
        self
    }

    /// Set the positive host-owned bounds.
    ///
    /// # Errors
    /// Returns invalid input for a zero or unrepresentable bound.
    pub fn with_limits(mut self, limits: CopyLimits) -> Result<Self, ToolError> {
        Bounds::new(limits.max_entries, limits.max_total_bytes)?;
        self.limits = limits;
        Ok(self)
    }

    /// Definition derived from the executed input and result types.
    pub fn definition() -> Definition {
        Definition::new::<CopyInput, CopyResult>(
            "copy",
            "Copy a file, or a directory with everything in it: destination is the copy's full path, ending with its name. Nothing is overwritten: an existing destination is refused. Missing parent directories are created. Copy only what the person asked for or agreed to.",
        )
    }

    /// Copy an entry within the limits.
    ///
    /// What a directory holds is counted first, and a symbolic link or a
    /// special entry anywhere in it is refused, before anything is written.
    /// The copy is then staged under a hidden name beside its destination and
    /// put in place whole, with each file's permission bits and modification
    /// time. A copy that fails or is cancelled is removed. Created parents
    /// can remain if the copy then fails.
    ///
    /// # Errors
    /// Returns invalid input, root/symlink/boundary/existing-destination
    /// refusal, limits, I/O failure or cancellation before the commit.
    pub async fn copy(
        &self,
        input: CopyInput,
        cancel: &CancellationToken,
    ) -> Result<Output<CopyResult>, ToolError> {
        let bounds = Bounds::new(self.limits.max_entries, self.limits.max_total_bytes)?;
        let source = self.source.clone();
        self.workspace
            .run(cancel, move |root, cancel| {
                apply(root, &source, &input, bounds, cancel)
            })
            .await
    }
}

/// Check and copy one entry under the workspace lock; blocking.
fn apply(
    root: &Root,
    source: &Root,
    input: &CopyInput,
    bounds: Bounds,
    cancel: &CancellationToken,
) -> Result<Output<CopyResult>, ToolError> {
    let entry = entries::existing(source, &input.source, COPIED)?;
    let target = entries::new_path(root, &input.destination)?;
    if entries::occupied(&target.path)? {
        return Err(entries::refuse_occupied(&target.relative));
    }
    entries::refuse_inside(&entry, &target.path, COPIED)?;
    entries::survey(source, &entry, bounds, cancel)?;
    mutation::check_cancel(cancel)?;
    let created_directories = mutation::create_parents(root, &target.parents, cancel)?;
    let parent = target
        .path
        .parent()
        .ok_or_else(|| ToolError::InvalidInput("destination must have a parent".into()))?;
    let copied = entries::stage_copy(source, &entry, parent, bounds, cancel)?;
    entries::commit_copy(copied.staged, &target.path, &target.relative)?;
    Ok(render(CopyResult {
        source: entry.relative,
        destination: target.relative,
        kind: entry.kind,
        files: copied.tally.files,
        directories: copied.tally.directories,
        bytes: copied.tally.bytes,
        created_directories,
    }))
}

fn render(data: CopyResult) -> Output<CopyResult> {
    let directories = if data.created_directories.is_empty() {
        String::new()
    } else {
        format!(", created_directories={:?}", data.created_directories)
    };
    let text = format!(
        "copy {:?} to {:?}: {}, files={}, directories={}, bytes={}{directories}\n",
        data.source, data.destination, data.kind, data.files, data.directories, data.bytes
    );
    Output::new(data, text)
}
