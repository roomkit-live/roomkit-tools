use std::fs;
use std::io;
use std::path::Path;

use roomkit_tools_core::{Definition, Output, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::paths::Root;
use crate::{Workspace, entries, mutation};

const RESOLVE: &str = "resolve the path";

/// A directory to create.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MakeDirectoryInput {
    /// Directory in the workspace; missing parents are created too.
    pub path: String,
}

impl MakeDirectoryInput {
    /// Create the directory `path`.
    pub fn new(path: impl Into<String>) -> Self {
        Self { path: path.into() }
    }
}

/// A directory that exists after the call.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct MakeDirectoryResult {
    /// Workspace-relative path, usable by `list` or `write`.
    pub path: String,
    /// Whether this call created it; false when it already existed.
    pub created: bool,
    /// Workspace-relative directories created by this call, outermost
    /// first, the directory itself included when created.
    pub created_directories: Vec<String>,
}

/// Create directories and their missing parents beneath an explicit root.
#[derive(Clone, Debug)]
pub struct MakeDirectoryTool {
    workspace: Workspace,
}

impl MakeDirectoryTool {
    /// Construct a tool with its own mutation serialization scope.
    ///
    /// # Errors
    /// Returns invalid input or I/O for an invalid root.
    pub async fn new(root: impl AsRef<Path>) -> Result<Self, ToolError> {
        Ok(Self::from_workspace(Workspace::new(root).await?))
    }

    /// Share serialization with other tools using clones of this workspace.
    pub fn from_workspace(workspace: Workspace) -> Self {
        Self { workspace }
    }

    /// Definition derived from the executed input and result types.
    pub fn definition() -> Definition {
        Definition::new::<MakeDirectoryInput, MakeDirectoryResult>(
            "make_directory",
            "Create a directory and its missing parents. A directory already there is no error: created says whether this call made it. Nothing is overwritten: a file at the path is refused. Create only what the person asked for or agreed to.",
        )
    }

    /// Create a directory and its missing parents (up to 64), outermost
    /// first; an existing directory, or a symbolic link to one in the
    /// workspace, is reported with `created: false`.
    ///
    /// # Errors
    /// Returns invalid input, refusal outside the root or of an existing
    /// file or link, I/O failure or cancellation before the first creation.
    pub async fn make_directory(
        &self,
        input: MakeDirectoryInput,
        cancel: &CancellationToken,
    ) -> Result<Output<MakeDirectoryResult>, ToolError> {
        self.workspace
            .run(cancel, move |root, cancel| apply(root, &input, cancel))
            .await
    }
}

/// Check and create one directory under the workspace lock; blocking.
fn apply(
    root: &Root,
    input: &MakeDirectoryInput,
    cancel: &CancellationToken,
) -> Result<Output<MakeDirectoryResult>, ToolError> {
    let written = entries::trimmed(&input.path);
    if !mutation::ends_with_name(written) {
        // `.`, `a/..`: a path that can only name an existing directory.
        let resolved = root.canonical(&root.join(written)?, RESOLVE)?;
        return existing(root, &resolved, &root.relative(&resolved)?);
    }
    let (path, parents) = mutation::write_destination(root, written)?;
    let relative = root.relative(&path)?;
    if entries::occupied(&path)? {
        return existing(root, &path, &relative);
    }
    let mut created_directories = mutation::create_parents(root, &parents, cancel)?;
    match fs::create_dir(&path) {
        Ok(()) => created_directories.push(relative.clone()),
        // Created since it was checked: by whom, is not this call's to say.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return existing(root, &path, &relative);
        }
        Err(error) => return Err(mutation::io("create the directory", error)),
    }
    Ok(render(MakeDirectoryResult {
        path: relative,
        created: true,
        created_directories,
    }))
}

/// The answer for an entry already at `path`: a directory, or a symbolic link
/// to one in the workspace, is there already; anything else is refused.
fn existing(
    root: &Root,
    path: &Path,
    relative: &str,
) -> Result<Output<MakeDirectoryResult>, ToolError> {
    let info = fs::symlink_metadata(path).map_err(|error| mutation::io(RESOLVE, error))?;
    let directory = if info.file_type().is_symlink() {
        root.canonical(path, RESOLVE)
            .is_ok_and(|target| target.is_dir())
    } else {
        info.is_dir()
    };
    if !directory {
        return Err(ToolError::AccessRefused(format!(
            "{relative:?} already exists and is not a directory; nothing is overwritten"
        )));
    }
    Ok(render(MakeDirectoryResult {
        path: relative.to_owned(),
        created: false,
        created_directories: Vec::new(),
    }))
}

fn render(data: MakeDirectoryResult) -> Output<MakeDirectoryResult> {
    let directories = if data.created_directories.is_empty() {
        String::new()
    } else {
        format!(", created_directories={:?}", data.created_directories)
    };
    let text = format!(
        "make_directory {:?}: created={}{directories}\n",
        data.path, data.created
    );
    Output::new(data, text)
}
