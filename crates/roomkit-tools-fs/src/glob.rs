use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use globset::GlobSet;
use roomkit_tools_core::{Definition, Output, ToolError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::ignores::Ignores;
use crate::paths::{self, PathPage, Root, first_entry, workspace_path};
use crate::walk::{self, Bounds, Scan, Start};
use crate::worker;

/// A glob search under a directory.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GlobInput {
    /// Glob relative to `path`; `**` crosses directories, `*` does not.
    pub pattern: String,
    /// Directory to search.
    #[serde(default = "workspace_path")]
    pub path: String,
    /// Also match what `.gitignore` and `.ignore` exclude, and `.git`.
    #[serde(default)]
    pub include_ignored: bool,
    /// First match, in path order.
    #[serde(default = "first_entry")]
    pub offset: NonZeroUsize,
    /// Match count, capped by the host.
    #[serde(default)]
    pub limit: Option<NonZeroUsize>,
}

impl GlobInput {
    /// Search the workspace root for `pattern`.
    pub fn new(pattern: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
            path: workspace_path(),
            include_ignored: false,
            offset: first_entry(),
            limit: None,
        }
    }
}

/// Host bounds for path discovery. At a traversal bound the search returns
/// what it found, flagged truncated, and names where it stopped.
#[derive(Clone, Copy, Debug)]
pub struct GlobLimits {
    /// Maximum matches per page. Default: 200.
    pub max_matches: usize,
    /// Maximum rendered bytes, the closing line of facts apart. Default: 50 KiB.
    pub max_output_bytes: usize,
    /// Maximum entries visited, including nonmatches and ignored entries;
    /// directories are visited in path order. Default: 10,000.
    pub max_scan_entries: usize,
    /// Maximum directory levels scanned; the starting directory is level
    /// one. A deeper directory is listed but not entered. Default: 32.
    pub max_depth: usize,
}

impl Default for GlobLimits {
    fn default() -> Self {
        Self {
            max_matches: 200,
            max_output_bytes: 50 * 1024,
            max_scan_entries: 10_000,
            max_depth: 32,
        }
    }
}

/// Recursive path search without following child symlinks.
///
/// Hidden entries are included. Unless `include_ignored`, what the
/// `.gitignore` and `.ignore` files of the workspace exclude, and `.git`, are
/// left out, unentered; in a Git repository, so is what its `info/exclude`
/// and the ignore files between its root and the workspace's exclude.
/// Files, directories and symlinks can match. Each call performs a fresh
/// bounded scan; at `max_scan_entries` or `max_depth` it returns what it
/// found, truncated. Pattern matching runs on a blocking worker, never on
/// the async executor.
#[derive(Clone, Debug)]
pub struct GlobTool {
    root: Root,
    limits: GlobLimits,
}

impl GlobTool {
    /// Construct a tool beneath an existing directory.
    ///
    /// # Errors
    /// Returns an I/O error for an unresolved root, or invalid input for a file.
    pub async fn new(root: impl AsRef<Path>) -> Result<Self, ToolError> {
        Ok(Self {
            root: Root::new(root).await?,
            limits: GlobLimits::default(),
        })
    }

    /// Use a host-authorized path scope for this call, keeping the configured limits.
    /// Each entry pairs a host-canonicalized absolute directory with its accepted
    /// spelling. Excluded absolute directories are private under the primary root.
    #[must_use]
    pub fn scoped(&self, roots: &[(PathBuf, PathBuf)], excluded: &[PathBuf]) -> Self {
        let mut next = self.clone();
        next.root = self.root.scoped(roots, excluded);
        next
    }

    /// Set positive host-owned bounds.
    ///
    /// # Errors
    /// Returns invalid input if any bound is zero.
    pub fn with_limits(mut self, limits: GlobLimits) -> Result<Self, ToolError> {
        if [
            limits.max_matches,
            limits.max_output_bytes,
            limits.max_scan_entries,
            limits.max_depth,
        ]
        .contains(&0)
        {
            return Err(ToolError::InvalidInput(
                "glob limits must be positive".into(),
            ));
        }
        self.limits = limits;
        Ok(self)
    }

    /// The definition derived from actual input and output types.
    pub fn definition() -> Definition {
        Definition::new::<GlobInput, PathPage>(
            "glob",
            "Find paths matching a glob, e.g. **/*.rs. Files, directories and symlinks match; hidden entries are included; what .gitignore or .ignore excludes, and .git, are left out unless include_ignored; child symlinks are not followed. A host bound reached mid-scan returns what was found, naming where it stopped (truncated_by, stopped_at); narrow path or pattern to see past it. Continue with next_offset.",
        )
    }

    /// Find one page of paths.
    ///
    /// Cancellation, or dropping the returned future, returns promptly; the
    /// blocking matching worker stops at its next check, before the next
    /// entry. Entries whose names are not UTF-8 are skipped and counted in
    /// `skipped_entries`, and a skipped directory is not searched.
    ///
    /// # Errors
    /// Returns invalid patterns or offsets, refusal outside the root,
    /// unsupported non-directories, I/O failures, an output limit failure,
    /// or an ignore file over its bounds.
    pub async fn glob(
        &self,
        input: GlobInput,
        cancel: &CancellationToken,
    ) -> Result<Output<PathPage>, ToolError> {
        worker::cancellable(cancel, |cancel| self.search(input, cancel)).await
    }

    /// Walk on the async side, then match and page on a blocking worker that
    /// observes `cancel`.
    async fn search(
        &self,
        input: GlobInput,
        cancel: CancellationToken,
    ) -> Result<Output<PathPage>, ToolError> {
        let matcher = paths::pattern(&input.pattern)?;
        let path = self.root.resolve(&input.path).await?;
        let prefix = self.root.prefix(&path)?;
        let scan = self.scan(&path, &input).await?;
        let searched = self.root.relative(&path)?;
        let limit = input
            .limit
            .map_or(self.limits.max_matches, NonZeroUsize::get)
            .min(self.limits.max_matches);
        let bytes = self.limits.max_output_bytes;
        worker::blocking("finish the path search", move || {
            let scan = matching(scan, &prefix, &matcher, &cancel)?;
            paths::page(searched, scan, input.offset, limit, bytes)
        })
        .await
    }
}

impl GlobTool {
    /// The entries below `path` that can match: the walk starts at the
    /// pattern's literal directories and stops at the levels it can reach.
    async fn scan(&self, path: &Path, input: &GlobInput) -> Result<Scan, ToolError> {
        let start = Start {
            ignores: Ignores::for_scan(&self.root, path, input.include_ignored).await?,
            directory: path.to_path_buf(),
            depth: 1,
        };
        let bounds = Bounds {
            max_scan_entries: self.limits.max_scan_entries,
            max_depth: self.limits.max_depth,
        };
        let directories = walk::literal_directories(&input.pattern);
        match walk::descend(&self.root, start, &directories, bounds.max_depth).await? {
            Some(start) => {
                walk::walk(&self.root, start, bounds, walk::match_depth(&input.pattern)).await
            }
            None => Ok(Scan::default()),
        }
    }
}

/// Keep the entries whose path below `prefix` matches; blocking, checking
/// `cancel` before each entry.
fn matching(
    scan: Scan,
    prefix: &str,
    matcher: &GlobSet,
    cancel: &CancellationToken,
) -> Result<Scan, ToolError> {
    let Scan {
        entries,
        skipped,
        ignored,
        stopped,
    } = scan;
    let mut kept = Vec::new();
    for entry in entries {
        worker::check(cancel)?;
        if entry
            .path
            .strip_prefix(prefix)
            .is_some_and(|relative| matcher.is_match(relative))
        {
            kept.push(entry);
        }
    }
    Ok(Scan {
        entries: kept,
        skipped,
        ignored,
        stopped,
    })
}
