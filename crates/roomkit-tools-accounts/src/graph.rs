mod catalog;
mod requests;

use super::{invalid, malformed, output};
use roomkit_tools_core::{Definition, Output, ToolError};
use serde_json::{Value, json};
use std::{fmt, future::Future, pin::Pin, sync::Arc};
use tokio_util::sync::CancellationToken;

#[derive(serde::Serialize, schemars::JsonSchema)]
struct Records {
    result: Vec<serde_json::Map<String, Value>>,
    more_available: bool,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
struct Receipt {
    result: String,
    id: Option<String>,
}

/// An authenticated request or an independent human review.
pub type GraphFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, ToolError>> + Send + 'a>>;

/// Trusted host boundary. Bind to one account, fix the origin to Graph /v1.0/me
/// and recheck delegated access before each request. Never retry writes.
pub trait GraphBackend: fmt::Debug + Send + Sync {
    /// Send the provided method, relative path and optional params or body.
    fn request<'a>(
        &'a self,
        request: Value,
        cancel: &'a CancellationToken,
    ) -> GraphFuture<'a, Value>;
    /// Review the operation, original arguments and verified current name once.
    fn approve<'a>(&'a self, review: Value, cancel: &'a CancellationToken)
    -> GraphFuture<'a, bool>;
}

/// Operations on one Microsoft service. The host supplies both access and review.
#[derive(Debug, Clone)]
pub struct MicrosoftGraph {
    service: String,
    write: bool,
    backend: Arc<dyn GraphBackend>,
}

impl MicrosoftGraph {
    /// Select calendar, mail, onedrive, contacts or todo for one account.
    /// # Errors
    /// Refuses unknown services.
    pub fn new(
        service: &str,
        write: bool,
        backend: Arc<dyn GraphBackend>,
    ) -> Result<Self, ToolError> {
        GraphCall::definitions(service, write)?;
        Ok(Self {
            service: service.into(),
            write,
            backend,
        })
    }

    /// List enabled operations without contacting the account.
    pub fn definitions(&self) -> Vec<Definition> {
        catalog::enabled(&self.service, self.write)
            .map(|op| op.definition.clone())
            .collect()
    }

    /// Whether the named operation can change this service.
    pub fn changes_state(&self, name: &str) -> bool {
        GraphCall::changes_state(&self.service, self.write, name)
    }

    /// Check read access, discarding the sample.
    /// # Errors
    /// Fails on denied access, provider errors or cancellation.
    pub async fn probe(&self, cancel: &CancellationToken) -> Result<(), ToolError> {
        self.run(None, json!({}), cancel).await.map(|_| ())
    }

    /// Run one enabled operation. Each mutation requires fresh approval.
    /// # Errors
    /// Refuses ungranted operations, invalid arguments, approval failures and malformed data.
    pub async fn call(
        &self,
        name: &str,
        arguments: Value,
        cancel: &CancellationToken,
    ) -> Result<Output<Value>, ToolError> {
        self.run(Some(name), arguments, cancel).await
    }

    async fn run(
        &self,
        name: Option<&str>,
        arguments: Value,
        cancel: &CancellationToken,
    ) -> Result<Output<Value>, ToolError> {
        let mut call = GraphCall::new(&self.service, self.write, name, arguments)?;
        let mut answer = Value::Null;
        loop {
            let (kind, data) = call.advance(&answer)?;
            answer = tokio::select! {
                biased;
                ()=cancel.cancelled()=>return Err(ToolError::Cancelled),
                result=async {match kind{
                    "request"=>self.backend.request(data,cancel).await,
                    "review"=>self.backend.approve(data,cancel).await.map(Value::Bool),
                    _=>Ok(data)
                }}=>result?,
            };
            if kind == "done" {
                return output(answer);
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Stage {
    Check,
    Review,
    Send,
    Finish,
    Done,
}

/// Private binding bridge. Each call owns its arguments and can issue a write
/// exactly once. The Python and Rust drivers only supply I/O to these steps.
#[doc(hidden)]
pub struct GraphCall {
    op: &'static catalog::Operation,
    args: Value,
    request: Value,
    fields: &'static str,
    stage: Stage,
    probe: bool,
}

impl fmt::Debug for GraphCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GraphCall")
            .field("stage", &self.stage)
            .finish_non_exhaustive()
    }
}

impl GraphCall {
    /// Identify enabled mutations.
    pub fn changes_state(service: &str, write: bool, name: &str) -> bool {
        catalog::enabled(service, write).any(|op| op.write && op.definition.name == name)
    }
    /// List the allowed operations without contacting Microsoft.
    /// # Errors
    /// Refuses unknown services.
    pub fn definitions(service: &str, write: bool) -> Result<Vec<Definition>, ToolError> {
        let defs: Vec<_> = catalog::enabled(service, write)
            .map(|op| op.definition.clone())
            .collect();
        if defs.is_empty() {
            return Err(invalid("Unknown Microsoft service."));
        }
        Ok(defs)
    }

    /// Build a read probe (None) or an operation on one granted service.
    /// # Errors
    /// Refuses unknown or disabled operations and invalid input.
    pub fn new(
        service: &str,
        write: bool,
        name: Option<&str>,
        arguments: Value,
    ) -> Result<Self, ToolError> {
        let probe = name.is_none();
        let op = catalog::enabled(service, write)
            .find(|op| name.map_or(!op.write, |n| op.definition.name == n))
            .ok_or_else(|| {
                ToolError::AccessRefused("This Microsoft tool is not enabled.".into())
            })?;
        let args = op.validate(arguments)?;
        let (request, fields, stage) = if op.write {
            let req = requests::write(op.name, &args)?;
            let stage = if req.get("method").and_then(Value::as_str) == Some("POST") {
                Stage::Review
            } else {
                Stage::Check
            };
            (req, "", stage)
        } else {
            let (req, fields) = requests::read(op.name, &args, probe)?;
            (req, fields, Stage::Send)
        };
        Ok(Self {
            op,
            args,
            request,
            fields,
            stage,
            probe,
        })
    }

    /// Advance a single-use conversation with the trusted host.
    /// # Errors
    /// Refuses unverified targets, reused calls, negative reviews and malformed results.
    pub fn advance(&mut self, answer: &Value) -> Result<(&'static str, Value), ToolError> {
        match std::mem::replace(&mut self.stage, Stage::Done) {
            Stage::Check => {
                self.stage = Stage::Review;
                Ok((
                    "request",
                    json!({"path":self.request.get("path"),"method":"GET"}),
                ))
            }
            Stage::Review => {
                let current = if self.request.get("method").and_then(Value::as_str) == Some("POST")
                {
                    None
                } else {
                    let (key, field) = if self.args.get("task_id").is_some() {
                        ("task_id", "title")
                    } else {
                        ("list_id", "displayName")
                    };
                    let label = answer
                        .get(field)
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty() && s.chars().count() <= 1024);
                    if answer.get("id") != self.args.get(key) || label.is_none() {
                        return Err(ToolError::AccessRefused(
                            "Could not verify the Microsoft item. List it again.".into(),
                        ));
                    }
                    label
                };
                self.stage = Stage::Send;
                Ok((
                    "review",
                    json!({"operation":self.op.name,"arguments":self.args,"current_name":current,"method":self.request.get("method")}),
                ))
            }
            Stage::Send => {
                if self.op.write && answer != &Value::Bool(true) {
                    return Err(ToolError::AccessRefused(
                        "The Microsoft action was not approved.".into(),
                    ));
                }
                self.stage = Stage::Finish;
                Ok(("request", self.request.clone()))
            }
            Stage::Finish => Ok(("done", self.finish(answer)?)),
            Stage::Done => Err(invalid("This Microsoft call has ended.")),
        }
    }

    fn finish(&self, result: &Value) -> Result<Value, ToolError> {
        if !result.is_object() {
            return Err(malformed());
        }
        if self.op.write {
            let outcome = match self.request.get("method").and_then(Value::as_str) {
                Some("PATCH") => "Updated",
                Some("DELETE") => "Deleted",
                _ if self.op.name == "send_mail" => "Accepted",
                _ => "Created",
            };
            return serde_json::to_value(Receipt {
                result: outcome.into(),
                id: result.get("id").and_then(Value::as_str).map(str::to_owned),
            })
            .map_err(|_| malformed());
        }
        let rows = if self.op.name == "get_message" {
            std::slice::from_ref(result)
        } else {
            result
                .get("value")
                .and_then(Value::as_array)
                .ok_or_else(malformed)?
                .as_slice()
        };
        if self.probe {
            return Ok(json!({}));
        }
        let mut items = Vec::new();
        for row in rows.iter().take(20) {
            let mut item = serde_json::Map::new();
            let record = row.as_object().ok_or_else(malformed)?;
            for key in self.fields.split(',') {
                if let Some(v) = record.get(key) {
                    item.insert(key.into(), v.clone());
                }
            }
            items.push(item);
        }
        let more = rows.len() > 20
            || result
                .get("@odata.nextLink")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty());
        serde_json::to_value(Records {
            result: items,
            more_available: more,
        })
        .map_err(|_| malformed())
    }

    /// Construct the standard public envelope in the binding.
    /// # Errors
    /// Rejects oversized model output.
    pub fn render(data: Value) -> Result<Output<Value>, ToolError> {
        output(data)
    }
}
