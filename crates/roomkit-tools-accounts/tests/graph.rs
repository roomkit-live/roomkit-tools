//! Exercise the public native interface with no external account or network.
use roomkit_tools_accounts::{GraphBackend, GraphFuture, MicrosoftGraph};
use roomkit_tools_core::ToolError;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Default)]
struct Host {
    calls: Mutex<Vec<Value>>,
    allow: bool,
}

impl GraphBackend for Host {
    fn request<'a>(
        &'a self,
        request: Value,
        _cancel: &'a CancellationToken,
    ) -> GraphFuture<'a, Value> {
        Box::pin(async move {
            self.calls
                .lock()
                .map_err(|_| ToolError::Cancelled)?
                .push(request.clone());
            Ok(if request.get("method") != Some(&json!("GET")) {
                json!({})
            } else if request.get("path") == Some(&json!("/todo/lists")) {
                json!({"value":[{"id":"L=","displayName":"Projects","secret":"private"}],"@odata.nextLink":"private"})
            } else {
                json!({"id":"T+","title":"Lunch","body":"private"})
            })
        })
    }
    fn approve<'a>(
        &'a self,
        review: Value,
        _cancel: &'a CancellationToken,
    ) -> GraphFuture<'a, bool> {
        Box::pin(async move {
            self.calls
                .lock()
                .map_err(|_| ToolError::Cancelled)?
                .push(review);
            Ok(self.allow)
        })
    }
}

#[tokio::test]
async fn discovery_reads_and_permissions() {
    let host = Arc::new(Host::default());
    let token = CancellationToken::new();
    for (service, reads, all) in [
        ("calendar", 1, 2),
        ("mail", 2, 3),
        ("onedrive", 1, 2),
        ("contacts", 1, 2),
        ("todo", 2, 8),
    ] {
        let read = MicrosoftGraph::new(service, false, Arc::<Host>::clone(&host)).unwrap();
        let write = MicrosoftGraph::new(service, true, Arc::<Host>::clone(&host)).unwrap();
        assert_eq!(read.definitions().len(), reads);
        let defs = write.definitions();
        assert_eq!(defs.len(), all);
        for d in defs {
            assert_eq!(d.input_schema["additionalProperties"], false);
            if write.changes_state(&d.name) {
                assert!(matches!(
                    read.call(&d.name, json!({}), &token).await,
                    Err(ToolError::AccessRefused(_))
                ));
            }
        }
    }
    assert!(host.calls.lock().unwrap().is_empty());
    let todo = MicrosoftGraph::new("todo", false, Arc::<Host>::clone(&host)).unwrap();
    todo.probe(&token).await.unwrap();
    let rows = todo
        .call("microsoft_todo_list_task_lists", json!({}), &token)
        .await
        .unwrap();
    assert_eq!(
        rows.data,
        json!({"result":[{"id":"L=","displayName":"Projects"}],"more_available":true})
    );
    assert!(!rows.text.contains("private"));
    let calls = host.calls.lock().unwrap();
    assert_eq!(calls[0]["params"], json!({"$top":1}));
    assert_eq!(calls[1]["params"], json!({"$top":20}));
}

#[tokio::test]
async fn verified_target_and_single_use_approval() {
    for allow in [false, true] {
        let token = CancellationToken::new();
        let host = Arc::new(Host {
            allow,
            ..Host::default()
        });
        let graph = MicrosoftGraph::new("todo", true, Arc::<Host>::clone(&host)).unwrap();
        let args = json!({"list_id":"L=","task_id":"T+"});
        let name = "microsoft_todo_delete_task";
        assert_eq!(graph.call(name, args.clone(), &token).await.is_ok(), allow);
        token.cancel();
        assert!(matches!(
            graph.call(name, args, &token).await,
            Err(ToolError::Cancelled)
        ));
        let calls = host.calls.lock().unwrap();
        assert_eq!(
            calls[0],
            json!({"method":"GET","path":"/todo/lists/L%3D/tasks/T%2B"})
        );
        assert_eq!(calls[1]["current_name"], "Lunch");
        assert!(!calls[1].to_string().contains("private"));
        assert_eq!(calls.len(), if allow { 3 } else { 2 });
        if allow {
            assert_eq!(
                calls[2],
                json!({"method":"DELETE","path":calls[0]["path"],"body":null})
            );
        }
    }
}
