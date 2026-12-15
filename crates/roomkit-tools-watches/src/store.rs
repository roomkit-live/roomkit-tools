use crate::Watch;
use roomkit_tools_core::ToolError;
use std::{fmt, sync::Mutex};

/// Fast local storage for one trusted scope. IDs must be unique across backends.
pub trait WatchStore: fmt::Debug + Send + Sync {
    /// Saved records, newest first.
    /// # Errors
    /// Storage unavailable.
    fn entries(&self) -> Result<Vec<Watch>, ToolError>;
    /// Atomic compare-and-swap. None before inserts, None after deletes.
    /// # Errors
    /// Storage unavailable. A stale snapshot returns false.
    fn replace(&self, before: Option<&Watch>, after: Option<&Watch>) -> Result<bool, ToolError>;
}

/// Independent in-memory storage.
#[derive(Default)]
pub struct MemoryWatchStore(Mutex<Vec<Watch>>);
impl fmt::Debug for MemoryWatchStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryWatchStore").finish_non_exhaustive()
    }
}
impl MemoryWatchStore {
    /// Empty storage, owned by the host.
    pub fn new() -> Self {
        Self::default()
    }
}
fn unavailable() -> ToolError {
    ToolError::UnsupportedResource("Watch storage unavailable".into())
}
impl WatchStore for MemoryWatchStore {
    fn entries(&self) -> Result<Vec<Watch>, ToolError> {
        Ok(self.0.lock().map_err(|_| unavailable())?.clone())
    }
    fn replace(&self, before: Option<&Watch>, after: Option<&Watch>) -> Result<bool, ToolError> {
        let mut rows = self.0.lock().map_err(|_| unavailable())?;
        let Some(key) = before.or(after).map(|w| &w.watch_id) else {
            return Ok(false);
        };
        if after.is_some_and(|w| w.watch_id != *key)
            || rows.iter().find(|w| w.watch_id == *key) != before
        {
            return Ok(false);
        }
        if let Some(index) = rows.iter().position(|w| w.watch_id == *key) {
            rows.remove(index);
            if let Some(w) = after {
                rows.insert(index, w.clone());
            }
        } else if let Some(w) = after {
            rows.insert(0, w.clone());
        }
        Ok(true)
    }
}
