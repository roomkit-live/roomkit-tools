use super::*;

fn op(action: &str, labels: &[&str]) -> ManageChecklistInput {
    let mut input = ManageChecklistInput::new(action);
    input.title = (action == "create").then(|| "Shopping".into());
    input.labels = Some(labels.iter().map(|s| (*s).into()).collect());
    input
}

#[tokio::test]
async fn atomic_edits_and_restore() {
    let t = ChecklistTool::new();
    let c = CancellationToken::new();
    let run = |input| t.manage_checklist(input, &c);
    assert!(run(ManageChecklistInput::new("status")).await.is_err());
    let create = op("create", &[" Tea ", "Coffee", "tea"]);
    assert_eq!(run(create.clone()).await.unwrap().data.changed, 2);
    assert!(run(op("check", &["Tea", "Bread"])).await.is_err());
    assert_eq!(run(op("check", &["TEA"])).await.unwrap().data.changed, 1);
    let saved = run(create).await.unwrap();
    assert_eq!(saved.data.changed, 0);
    assert!(saved.data.items[0].checked);
    let restored = ChecklistTool::new()
        .with_initial(serde_json::from_str(&saved.text).unwrap())
        .unwrap();
    assert_eq!(run(op("uncheck", &["Tea"])).await.unwrap().data.changed, 1);
    assert_eq!(
        restored
            .manage_checklist(ManageChecklistInput::new("show"), &c)
            .await
            .unwrap()
            .data,
        saved.data
    );
    assert!(run(op("remove", &["Tea", "Coffee"])).await.is_err());
    assert_eq!(
        run(op("remove", &["Coffee"]))
            .await
            .unwrap()
            .data
            .items
            .len(),
        1
    );
}

#[tokio::test]
async fn cancelled_and_oversized_edits_leave_state_untouched() {
    let t = ChecklistTool::new();
    let c = CancellationToken::new();
    let mut full = op("create", &[]);
    full.labels = Some((0..LIMIT).map(|i| i.to_string()).collect());
    let saved = t.manage_checklist(full, &c).await.unwrap().data;
    assert!(t.manage_checklist(op("add", &["Extra"]), &c).await.is_err());
    c.cancel();
    assert!(matches!(
        t.manage_checklist(op("check", &["0"]), &c).await,
        Err(ToolError::Cancelled)
    ));
    let after = t
        .manage_checklist(
            ManageChecklistInput::new("status"),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(after.data.items, saved.items);
}

#[tokio::test]
async fn clones_serialize_changes() {
    let t = ChecklistTool::new();
    let other = t.clone();
    let c = CancellationToken::new();
    t.manage_checklist(op("create", &["Tea"]), &c)
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        t.manage_checklist(op("check", &["Tea"]), &c),
        other.manage_checklist(op("add", &["Milk"]), &c)
    );
    a.unwrap();
    b.unwrap();
    let list = t
        .manage_checklist(ManageChecklistInput::new("status"), &c)
        .await
        .unwrap()
        .data;
    assert_eq!(list.items.len(), 2);
    assert!(list.items[0].checked);
}
