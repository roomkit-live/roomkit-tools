//! Secret entries, their checks and the native stores. A value crosses only in
//! `read` and `store`, towards the host's own code.
use super::{Cancellation, InvalidInputError, ToolError, tool_error};
use pyo3::prelude::*;
use roomkit_tools_secrets::{
    KeychainBackend, ListSecretsInput, ListSecretsTool, OnePasswordBackend, OnePasswordConfig,
    SecretBackend, SecretEntry, SecretFuture, SecretValue, SecretVault, check_value,
    render_secrets,
};
use std::{collections::BTreeMap, sync::Arc};
use tokio_util::sync::CancellationToken;

type Checked<T> = Result<T, roomkit_tools_core::ToolError>;

fn encode(value: &impl serde::Serialize) -> PyResult<String> {
    serde_json::to_string(value).map_err(|_| ToolError::new_err("Cannot list the secrets"))
}

/// The name of a store that Python calls itself.
#[derive(Debug)]
struct Named(String);

impl SecretBackend for Named {
    fn name(&self) -> &str {
        &self.0
    }
    fn check(&self, _: &str) -> Checked<()> {
        Ok(())
    }
    fn read<'a>(&'a self, _: &'a str, _: &'a str, _: &'a CancellationToken) -> SecretFuture<'a> {
        Box::pin(async {
            Err(roomkit_tools_core::ToolError::UnsupportedResource(
                "This store is read from Python.".into(),
            ))
        })
    }
}

#[pyclass(name = "_SecretVault", frozen, module = "roomkit_tools._native")]
pub(super) struct PythonSecretVault(SecretVault);

#[pymethods]
impl PythonSecretVault {
    #[new]
    fn new(entries: &str, stores: Vec<String>) -> PyResult<Self> {
        let entries: Vec<SecretEntry> = serde_json::from_str(entries)
            .map_err(|_| InvalidInputError::new_err("Invalid secret entry"))?;
        let named = |name| Arc::new(Named(name)) as Arc<dyn SecretBackend>;
        SecretVault::new(entries, stores.into_iter().map(named).collect())
            .map(Self)
            .map_err(|e| tool_error(&e))
    }
    #[staticmethod]
    fn definition_json() -> PyResult<String> {
        encode(&ListSecretsTool::definition())
    }
    #[staticmethod]
    #[pyo3(name = "check_value")]
    fn check(value: &str) -> PyResult<()> {
        check_value(value).map_err(|e| tool_error(&e))
    }
    /// The position of the entry, in the order given.
    fn check_fill(&self, reference: &str, application: &str) -> PyResult<usize> {
        let found = self.0.check_fill(reference, application);
        let entry = found.map_err(|e| tool_error(&e))?;
        let mut entries = self.0.entries().iter();
        entries
            .position(|known| known == entry)
            .ok_or_else(|| ToolError::new_err("Unknown secret"))
    }
    fn list_secrets(&self, arguments: &str) -> PyResult<String> {
        let _: ListSecretsInput = serde_json::from_str(arguments)
            .map_err(|_| InvalidInputError::new_err("list_secrets takes no argument"))?;
        encode(&render_secrets(&self.0).map_err(|e| tool_error(&e))?)
    }
}

#[pyclass(name = "_SecretStore", frozen, module = "roomkit_tools._native")]
pub(super) struct PythonSecretStore {
    store: Arc<dyn SecretBackend>,
    keychain: Option<KeychainBackend>,
}

impl PythonSecretStore {
    fn writable(&self) -> PyResult<KeychainBackend> {
        let keychain = self.keychain.clone();
        keychain.ok_or_else(|| ToolError::new_err("This store is read-only"))
    }
}

#[pymethods]
impl PythonSecretStore {
    #[staticmethod]
    fn keychain(service: String) -> Self {
        let keychain = KeychainBackend::new(service);
        Self {
            store: Arc::new(keychain.clone()),
            keychain: Some(keychain),
        }
    }
    #[staticmethod]
    #[pyo3(signature = (name, program, account, timeout))]
    fn one_password(
        name: String,
        program: String,
        account: Option<String>,
        timeout: f64,
    ) -> PyResult<Self> {
        let store = OnePasswordBackend::new(OnePasswordConfig {
            name,
            program: program.into(),
            account,
            timeout,
        });
        Ok(Self {
            store: Arc::new(store.map_err(|e| tool_error(&e))?),
            keychain: None,
        })
    }
    fn name(&self) -> &str {
        self.store.name()
    }
    fn check(&self, locator: &str) -> PyResult<()> {
        self.store.check(locator).map_err(|e| tool_error(&e))
    }
    fn read<'py>(
        &self,
        py: Python<'py>,
        locator: String,
        field: String,
        cancellation: &Cancellation,
    ) -> PyResult<Bound<'py, PyAny>> {
        let store = Arc::clone(&self.store);
        let token = cancellation.token.clone();
        let guard = token.clone().drop_guard();
        crate::runtime::future_into_py(py, async move {
            let _guard = guard;
            let read = store.read(&locator, &field, &token).await;
            let value = read.map_err(|e| tool_error(&e))?;
            Ok(value.expose().to_owned())
        })
    }
    #[pyo3(name = "store")]
    fn save<'py>(
        &self,
        py: Python<'py>,
        locator: String,
        values: BTreeMap<String, String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let keychain = self.writable()?;
        let hide = |(field, value)| (field, SecretValue::new(value));
        let values = values.into_iter().map(hide).collect();
        crate::runtime::future_into_py(py, async move {
            let saved = keychain.store(&locator, values).await;
            saved.map_err(|e| tool_error(&e))
        })
    }
    fn remove<'py>(&self, py: Python<'py>, locator: String) -> PyResult<Bound<'py, PyAny>> {
        let keychain = self.writable()?;
        crate::runtime::future_into_py(py, async move {
            let removed = keychain.remove(&locator).await;
            removed.map_err(|e| tool_error(&e))
        })
    }
}
