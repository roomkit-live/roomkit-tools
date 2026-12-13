//! Filesystem tools that a host selects and instantiates individually.
//!
//! Read, list and search beneath a canonical root without changing the
//! process's working directory; write, edit, patch, move, copy, make
//! directories and put entries in the system's trash, never replacing or
//! deleting what a call did not name. Tools are instantiated independently.
//! Each tool's limits type documents its bounds. Root checks assume a
//! host-controlled workspace; they do not provide OS sandboxing.

#![forbid(unsafe_code)]

mod copy;
mod diff;
mod diff_align;
mod diff_render;
mod directory;
mod edit;
mod entries;
pub mod events;
mod glob;
mod grep;
mod grep_include;
mod grep_page;
mod grep_read;
mod grep_scan;
mod ignores;
mod line_endings;
mod list;
mod moves;
mod mutation;
mod patch;
mod patch_prepare;
mod paths;
mod preview;
mod read;
mod revision;
mod trash;
mod walk;
mod worker;
mod write;

pub use copy::{CopyInput, CopyLimits, CopyResult, CopyTool};
pub use diff::{DiffHunk, DiffInput, DiffLimits, DiffLine, DiffLineKind, DiffResult, DiffTool};
pub use directory::{MakeDirectoryInput, MakeDirectoryResult, MakeDirectoryTool};
pub use edit::{EditInput, EditLimits, EditResult, EditTool};
pub use glob::{GlobInput, GlobLimits, GlobTool};
pub use grep::{GrepInput, GrepLimits, GrepMatch, GrepPage, GrepTool};
pub use list::{ListInput, ListLimits, ListTool};
pub use moves::{MoveInput, MoveLimits, MoveResult, MoveTool};
pub use mutation::Workspace;
pub use patch::{
    PatchApplied, PatchChange, PatchFailure, PatchInput, PatchLimits, PatchOperation, PatchPreview,
    PatchResult, PatchTool,
};
pub use paths::{PathEntry, PathKind, PathPage};
pub use preview::MutationPreview;
pub use read::{ReadInput, ReadLimits, ReadLine, ReadPage, ReadTool};
pub use trash::{TrashInput, TrashResult, TrashTool};
pub use write::{WriteInput, WriteLimits, WriteResult, WriteTool};

// The README's example is compiled and run as a doctest.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
