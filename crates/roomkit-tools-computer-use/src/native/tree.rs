//! Bounded traversal. Decide whether the node is safe before reading even its label.
use super::{Result, check};
use crate::MAX_TEXT;
use tokio_util::sync::CancellationToken;

const MAX_NODES: usize = 1024;
const MAX_DEPTH: usize = 32;

pub(super) trait Element: Sized {
    /// None hides the entire subtree, including its labels and children.
    fn public_role(&self) -> Result<Option<String>>;
    fn origin(&self, _role: &str) -> Result<Option<String>> {
        Ok(None)
    }
    fn labels(&self) -> Result<Vec<String>>;
    fn children(&self, limit: usize) -> Result<(Vec<Self>, bool)>;
}

pub(super) fn read<E: Element>(root: E, cancel: &CancellationToken) -> Result<(String, bool)> {
    visit(root, cancel, |_, _, _| {})
}

pub(super) fn visit<E: Element>(
    root: E,
    cancel: &CancellationToken,
    mut visitor: impl FnMut(u32, &E, Option<&str>),
) -> Result<(String, bool)> {
    let mut row = 0;
    let mut pending = vec![(0, root)];
    let mut budget = MAX_NODES - 1;
    let mut tree = String::new();
    let mut truncated = false;
    while let Some((depth, node)) = pending.pop() {
        check(cancel)?;
        let Some(role) = node.public_role()? else {
            continue;
        };
        row += 1;
        let labels = node.labels()?;
        let mut line = format!("{}- [{row}] {role}", "  ".repeat(depth));
        if let Some(origin) = node.origin(&role)? {
            line.push_str(" origin=");
            line.push_str(&origin);
        }
        for label in &labels {
            let quoted = serde_json::to_string(label).map_err(|_| super::stale())?;
            line.push(' ');
            line.push_str(&quoted);
        }
        line.push('\n');
        let remaining = MAX_TEXT - tree.len();
        tree.push_str(
            line.get(..line.floor_char_boundary(remaining.min(line.len())))
                .unwrap_or_default(),
        );
        if line.len() > remaining {
            truncated = true;
            break;
        }
        visitor(row, &node, labels.first().map(String::as_str));
        check(cancel)?;
        let limit = if depth == MAX_DEPTH { 0 } else { budget };
        let (children, more) = node.children(limit)?;
        truncated |= more || children.len() > limit;
        budget -= children.len().min(limit);
        pending.extend(
            children
                .into_iter()
                .take(limit)
                .rev()
                .map(|child| (depth + 1, child)),
        );
    }
    Ok((tree, truncated))
}
