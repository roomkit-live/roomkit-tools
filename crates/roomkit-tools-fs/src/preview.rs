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
    /// Bounded unified diff or an omission notice for large inputs. Empty
    /// when the comparison ran and there are no differences.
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
    // The mutation already passed its own limits. Comparison limits alone
    // must not make a valid edit of a large source file impossible to review.
    let (text, clipped) = match diff::preview(
        original,
        after,
        &labels,
        limits,
        limits.max_output_bytes,
        cancel,
    ) {
        Ok(diff) => (diff.text, diff.clipped),
        Err(ToolError::LimitExceeded(_)) => (
            "File exceeds the comparison limit. Review the exact arguments.".into(),
            true,
        ),
        Err(error) => return Err(error),
    };
    Ok(MutationPreview {
        expected_revision: before.map(|s| revision::of(&s.bytes)),
        text,
        clipped,
    })
}
