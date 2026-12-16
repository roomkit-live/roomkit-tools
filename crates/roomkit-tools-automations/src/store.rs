use crate::Automation;
use roomkit_tools_core::ToolError;
use std::{fmt, sync::Mutex};

/// One private scope. Use a shared, atomic store when several hosts can claim work.
pub trait AutomationStore: fmt::Debug + Send + Sync {
    /// Read snapshots, newest first.
    /// # Errors
    /// The store is unavailable.
    fn entries(&self) -> Result<Vec<Automation>, ToolError>;
    /// Atomically compare and swap. Absent before inserts, absent after deletes.
    /// Return false on conflict, including an existing key on insert.
    /// # Errors
    /// The store is unavailable.
    fn replace(
        &self,
        before: Option<&Automation>,
        after: Option<&Automation>,
    ) -> Result<bool, ToolError>;
}

/// Independent, process-local store.
#[derive(Default)]
pub struct MemoryAutomationStore(Mutex<Vec<Automation>>);

impl fmt::Debug for MemoryAutomationStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryAutomationStore")
            .finish_non_exhaustive()
    }
}

impl MemoryAutomationStore {
    /// Empty local store.
    pub fn new() -> Self {
        Self::default()
    }
}

fn unavailable() -> ToolError {
    ToolError::UnsupportedResource("Automation storage unavailable".into())
}

impl AutomationStore for MemoryAutomationStore {
    fn entries(&self) -> Result<Vec<Automation>, ToolError> {
        Ok(self.0.lock().map_err(|_| unavailable())?.clone())
    }

    fn replace(
        &self,
        before: Option<&Automation>,
        after: Option<&Automation>,
    ) -> Result<bool, ToolError> {
        let Some(id) = before.or(after).map(|a| &a.automation_id) else {
            return Ok(false);
        };
        let mut rows = self.0.lock().map_err(|_| unavailable())?;
        let index = rows.iter().position(|a| a.automation_id == *id);
        if after.is_some_and(|a| a.automation_id != *id)
            || index.and_then(|i| rows.get(i)) != before
        {
            return Ok(false);
        }
        if let Some(i) = index {
            rows.remove(i);
        }
        if let Some(a) = after {
            rows.insert(index.unwrap_or(0), a.clone());
        }
        Ok(true)
    }
}
