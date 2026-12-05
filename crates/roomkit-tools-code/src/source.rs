use std::path::{Path, PathBuf};

use roomkit_tools_core::{ToolError, WorkspaceRoot};
use tokio::fs::{self, File};
use tokio::io::AsyncReadExt;

use crate::CodeLanguage;

pub(crate) async fn root(given: &Path) -> Result<WorkspaceRoot, ToolError> {
    let path = fs::canonicalize(given)
        .await
        .map_err(|source| ToolError::Io {
            operation: "resolve the workspace root",
            source,
        })?;
    if !fs::metadata(&path)
        .await
        .map_err(|source| ToolError::Io {
            operation: "inspect the workspace root",
            source,
        })?
        .is_dir()
    {
        return Err(ToolError::InvalidInput(
            "workspace root must be a directory".into(),
        ));
    }
    let given = std::path::absolute(given).unwrap_or_else(|_| path.clone());
    Ok(WorkspaceRoot::new(path, &given))
}

pub(crate) async fn load(
    root: &WorkspaceRoot,
    input: &str,
    language: Option<CodeLanguage>,
    max_bytes: usize,
) -> Result<(PathBuf, CodeLanguage, String), ToolError> {
    let path = resolve(root, input).await?;
    let info = fs::metadata(&path).await.map_err(|source| ToolError::Io {
        operation: "inspect the source file",
        source,
    })?;
    // The file's type before its extension: a directory is no source file,
    // whatever its name.
    if !info.is_file() {
        return Err(ToolError::UnsupportedResource(
            "code_outline accepts regular files only".into(),
        ));
    }
    let language = language.map_or_else(|| infer_language(&path, input), Ok)?;
    let text = read_text(&path, info.len(), max_bytes).await?;
    Ok((path, language, text))
}

/// The UTF-8 text of the regular file at `path`, `length` bytes long when
/// inspected, refused past `max_bytes` even if it grew since.
async fn read_text(path: &Path, length: u64, max_bytes: usize) -> Result<String, ToolError> {
    let maximum = u64::try_from(max_bytes)
        .map_err(|_| ToolError::InvalidInput("max_file_bytes is too large".into()))?;
    if length > maximum {
        return Err(ToolError::LimitExceeded(
            "source exceeds max_file_bytes".into(),
        ));
    }
    let file = File::open(path).await.map_err(|source| ToolError::Io {
        operation: "open the source file",
        source,
    })?;
    let mut bytes = Vec::new();
    file.take(maximum + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|source| ToolError::Io {
            operation: "read the source file",
            source,
        })?;
    if bytes.len() > max_bytes {
        return Err(ToolError::LimitExceeded(
            "source exceeds max_file_bytes".into(),
        ));
    }
    if bytes.contains(&0) {
        return Err(ToolError::UnsupportedResource(
            "source contains NUL bytes".into(),
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| ToolError::UnsupportedResource("source must be UTF-8".into()))
}

/// Join and canonicalize `input` on a blocking worker, refusing it outside
/// the root whether or not it exists; see [`WorkspaceRoot::resolve`].
async fn resolve(root: &WorkspaceRoot, input: &str) -> Result<PathBuf, ToolError> {
    const OPERATION: &str = "resolve the source path";
    let path = root.join(input)?;
    let root = root.clone();
    tokio::task::spawn_blocking(move || {
        root.resolve(&path, OPERATION, |path| std::fs::canonicalize(path))
    })
    .await
    .map_err(|source| ToolError::Io {
        operation: OPERATION,
        source: std::io::Error::other(source),
    })?
}

/// The language of `path`'s extension. Another file is refused naming the
/// path the model gave, `input`, for the model to read it instead: setting
/// `language` would parse it using an explicitly selected grammar.
fn infer_language(path: &Path, input: &str) -> Result<CodeLanguage, ToolError> {
    match path.extension().and_then(std::ffi::OsStr::to_str) {
        Some("ts" | "mts" | "cts") => Ok(CodeLanguage::Typescript),
        Some("tsx") => Ok(CodeLanguage::Tsx),
        Some("rs") => Ok(CodeLanguage::Rust),
        Some("py" | "pyi") => Ok(CodeLanguage::Python),
        _ => Err(ToolError::UnsupportedResource(format!(
            "code_outline reads .rs, .py, .pyi, .ts, .mts, .cts and .tsx files; use read for {input}"
        ))),
    }
}
