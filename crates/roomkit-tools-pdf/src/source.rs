//! Blocking file access beneath the workspace root.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use roomkit_tools_core::{ToolError, WorkspaceRoot};

pub(crate) fn root(given: &Path) -> Result<WorkspaceRoot, ToolError> {
    let io = |source| ToolError::Io {
        operation: "resolve the workspace root",
        source,
    };
    let path = fs::canonicalize(given).map_err(io)?;
    if !fs::metadata(&path).map_err(io)?.is_dir() {
        return Err(ToolError::InvalidInput(
            "workspace root must be a directory".into(),
        ));
    }
    let given = std::path::absolute(given).unwrap_or_else(|_| path.clone());
    Ok(WorkspaceRoot::new(path, &given))
}

/// The workspace-relative name and the bytes of a regular file, refused past
/// `maximum` even if it grows while it is read.
pub(crate) fn load(
    root: &WorkspaceRoot,
    input: &str,
    maximum: usize,
) -> Result<(String, Vec<u8>), ToolError> {
    let io = |operation| move |source| ToolError::Io { operation, source };
    let path = root.resolve(&root.join(input)?, "resolve the PDF path", |path| {
        fs::canonicalize(path)
    })?;
    let info = fs::metadata(&path).map_err(io("inspect the PDF file"))?;
    if !info.is_file() {
        return Err(ToolError::UnsupportedResource(
            "pdf_read accepts regular files only".into(),
        ));
    }
    let too_large = || ToolError::LimitExceeded("PDF exceeds max_file_bytes".into());
    let bound = u64::try_from(maximum).unwrap_or(u64::MAX);
    if info.len() > bound {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .map_err(io("open the PDF file"))?
        .take(bound.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(io("read the PDF file"))?;
    if bytes.len() > maximum {
        return Err(too_large());
    }
    Ok((root.relative(&path)?, bytes))
}
