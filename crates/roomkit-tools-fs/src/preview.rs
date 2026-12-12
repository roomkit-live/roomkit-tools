//! Read-only comparisons made with the mutation's own validation and text rules.
use crate::{DiffLimits, diff, diff_render::Labels, mutation, revision};
use roomkit_tools_core::ToolError;
use tokio_util::sync::CancellationToken;

/// A file change calculated under the workspace lock. The caller must pass
/// the revision back on commit, or disable overwrite if the target was absent.
#[derive(Debug)]
pub struct MutationPreview {
    /// Revision of the original file, or none for a new file.
    pub expected_revision: Option<String>,
    /// Bounded unified diff for review, empty when there are no differences.
    pub text: String,
    /// Whether some of the changes did not fit in the diff.
    pub clipped: bool,
}

pub(crate) fn render(
    path: &str,
    before: Option<&mutation::Snapshot>,
    after: &str,
    cancel: &CancellationToken,
) -> Result<MutationPreview, ToolError> {
    let limits = DiffLimits::default();
    let original = before.map_or(Ok(""), |s| mutation::validate_text(&s.bytes))?;
    let labels = Labels {
        old: if before.is_some() { path } else { "/dev/null" },
        new: path,
    };
    let diff = diff::preview(
        original,
        after,
        &labels,
        limits,
        limits.max_output_bytes,
        cancel,
    )?;
    Ok(MutationPreview {
        expected_revision: before.map(|s| revision::of(&s.bytes)),
        text: diff.text,
        clipped: diff.clipped,
    })
}
