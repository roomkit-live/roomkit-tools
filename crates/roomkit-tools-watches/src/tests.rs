use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug)]
struct Quotes(AtomicUsize);
impl WatchBackend for Quotes {
    fn name(&self) -> &'static str {
        "quotes"
    }
    fn read<'a>(
        &'a self,
        resource: &'a str,
        measure: &'a str,
        reading_unit: &'a str,
        _cancel: &'a CancellationToken,
    ) -> WatchFuture<'a> {
        Box::pin(async move {
            assert_eq!(
                (resource, measure, reading_unit),
                ("EXAMPLE", "last", "USD")
            );
            Ok(match self.0.fetch_add(1, Ordering::SeqCst) {
                0 => None,
                1 => Some(12.5),
                _ => Some(13.0),
            })
        })
    }
}

fn create() -> ManageWatchesInput {
    ManageWatchesInput {
        title: Some("Quote".into()),
        resource: Some("EXAMPLE".into()),
        measure: Some("last".into()),
        reading_unit: Some("USD".into()),
        comparison: Some("changed".into()),
        threshold: Some(12.5),
        ..ManageWatchesInput::new("create")
    }
}

#[tokio::test]
async fn pending_then_verified_change() -> Result<(), ToolError> {
    let store = Arc::new(MemoryWatchStore::new());
    let source = Arc::new(Quotes(AtomicUsize::new(0)));
    let tool = WatchTool::new(
        Arc::<Quotes>::clone(&source),
        Arc::<MemoryWatchStore>::clone(&store),
    );
    let token = CancellationToken::new();
    let plan = tool.manage_watches(create(), &token).await?.data;
    assert!(plan.approval_required && store.entries()?.is_empty());
    assert_eq!(source.0.load(Ordering::SeqCst), 0);
    tool.commit(&plan, "ticket")?;
    assert!(tool.commit(&plan, "ticket").is_err());
    for (expected, state) in [
        (None, "active"),
        (Some(12.5), "active"),
        (Some(13.0), "matched"),
    ] {
        let before = store.entries()?.remove(0);
        let Some(after) = tool.check(&before, &token).await? else {
            return Err(ToolError::Cancelled);
        };
        assert_eq!((after.value, after.state.as_str()), (expected, state));
        assert!(tool.check(&before, &token).await?.is_none());
    }
    let saved = store.entries()?.remove(0);
    assert!(saved.due.is_none());
    assert_eq!(saved.history.len(), 3);
    assert!(tool.check(&saved, &token).await.is_err());
    assert_eq!(source.0.load(Ordering::SeqCst), 3);
    token.cancel();
    assert!(matches!(
        tool.manage_watches(create(), &token).await,
        Err(ToolError::Cancelled)
    ));
    Ok(())
}

#[test]
fn stale_pause_and_unknown_values() -> Result<(), ToolError> {
    let request = plan_watch("quotes", create(), vec![])?.data;
    let Some(mut watch) = commit_watch("quotes", &request, "a")? else {
        return Err(ToolError::Cancelled);
    };
    assert!(record_watch("another", watch.clone(), Some(0.0), false).is_err());
    for _ in 0..34 {
        watch = record_watch("quotes", watch, Some(f64::NAN), false)?;
    }
    assert_eq!(watch.history.len(), 32);
    assert_eq!(watch.state, "active");
    assert!(watch.value.is_none());
    let store = MemoryWatchStore::new();
    assert!(store.replace(None, Some(&watch))?);
    let mut pause = ManageWatchesInput::new("pause");
    pause.watch_id = Some("a".into());
    let paused = commit_watch(
        "quotes",
        &plan_watch("quotes", pause, store.entries()?)?.data,
        "a",
    )?;
    assert!(store.replace(Some(&watch), paused.as_ref())?);
    assert!(!store.replace(Some(&watch), None)?);
    Ok(())
}
