use super::*;

fn tea() -> ManageRecipeInput {
    let mut input = ManageRecipeInput::new("create");
    input.title = Some(" Tea ".into());
    input.servings = Some(2);
    input.ingredients = Some(vec!["2 tea bags".into(), "500 ml water".into()]);
    input.steps = Some(vec![
        "Heat water.".into(),
        "Add tea.".into(),
        "Steep.".into(),
    ]);
    input
}

#[tokio::test]
async fn followups_share_progress_without_wrapping() {
    let backend = Arc::new(MemoryRecipeBackend::new());
    let tool = RecipeTool::new(Arc::<MemoryRecipeBackend>::clone(&backend));
    let other = tool.clone();
    let token = CancellationToken::new();
    let initial = tool.manage_recipe(tea(), &token).await.unwrap();
    assert_eq!(initial.data.title, "Tea");
    assert_eq!(initial.data.servings, Some(2));
    assert_eq!(serde_json::to_string(&initial.data).unwrap(), initial.text);
    for (action, step, ingredients) in [
        ("previous", 1, false),
        ("next", 2, false),
        ("ingredients", 2, true),
        ("status", 2, true),
        ("show", 2, true),
        ("resume", 2, false),
        ("next", 3, false),
        ("next", 3, false),
        ("previous", 2, false),
    ] {
        let current = other
            .manage_recipe(ManageRecipeInput::new(action), &token)
            .await
            .unwrap()
            .data;
        assert_eq!(
            (current.step, current.showing_ingredients),
            (step, ingredients)
        );
        assert_eq!(backend.load().unwrap(), Some(current));
    }
}

#[tokio::test]
async fn invalid_or_cancelled_updates_keep_previous_snapshot() {
    let backend = Arc::new(MemoryRecipeBackend::new());
    let tool = RecipeTool::new(Arc::<MemoryRecipeBackend>::clone(&backend));
    let token = CancellationToken::new();
    let initial = tool.manage_recipe(tea(), &token).await.unwrap().data;
    let mut empty = tea();
    empty.steps = Some(vec![]);
    let mut stale = tea();
    stale.action = "next".into();
    let mut invalid_step = ManageRecipeInput::new("go_to");
    invalid_step.step = Some(4);
    let mut invalid_servings = tea();
    invalid_servings.servings = Some(0);
    let mut excessive = tea();
    excessive.ingredients = Some(vec!["sugar".into(); 25]);
    for input in [empty, stale, invalid_step, invalid_servings, excessive] {
        assert!(tool.manage_recipe(input, &token).await.is_err());
    }
    token.cancel();
    assert!(matches!(
        tool.manage_recipe(ManageRecipeInput::new("next"), &token)
            .await,
        Err(ToolError::Cancelled)
    ));
    assert_eq!(backend.load().unwrap(), Some(initial));
}

#[tokio::test]
async fn host_controls_scope_and_external_changes() {
    let store = Arc::new(MemoryRecipeBackend::new());
    let first = RecipeTool::new(Arc::<MemoryRecipeBackend>::clone(&store));
    let separate = RecipeTool::new(Arc::new(MemoryRecipeBackend::new()));
    let token = CancellationToken::new();
    let mut changed = first.manage_recipe(tea(), &token).await.unwrap().data;
    changed.step = 2;
    store.save(&changed).unwrap();
    let read = ManageRecipeInput::new("status");
    assert_eq!(
        first
            .manage_recipe(read.clone(), &token)
            .await
            .unwrap()
            .data,
        changed
    );
    assert!(separate.manage_recipe(read, &token).await.is_err());
    let mut to = ManageRecipeInput::new("go_to");
    to.step = Some(3);
    assert_eq!(first.manage_recipe(to, &token).await.unwrap().data.step, 3);
}
