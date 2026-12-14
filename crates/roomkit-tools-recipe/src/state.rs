//! A single validated transition shared with Python's host-supplied backends.
use super::{ManageRecipeInput, RecipeResult};
use roomkit_tools_core::{Output, ToolError};

fn invalid(reason: &str) -> ToolError {
    ToolError::InvalidInput(reason.into())
}

fn line(text: &str, limit: usize, reason: &str) -> Result<String, ToolError> {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() || clean.chars().count() > limit || clean.chars().any(char::is_control) {
        return Err(invalid(reason));
    }
    Ok(clean)
}

fn validate(recipe: &mut RecipeResult) -> Result<(), ToolError> {
    recipe.title = line(
        &recipe.title,
        96,
        "Provide a recipe title of up to 96 characters.",
    )?;
    if recipe.servings.is_some_and(|v| !(1..=1000).contains(&v)) {
        return Err(invalid("Servings must be between 1 and 1000."));
    }
    if !(1..=24).contains(&recipe.steps.len()) || !(1..=recipe.steps.len()).contains(&recipe.step) {
        return Err(invalid(
            "Provide 1 to 24 steps and a valid instruction number.",
        ));
    }
    if recipe.ingredients.len() > 24
        || (recipe.showing_ingredients && recipe.ingredients.is_empty())
    {
        return Err(invalid("Provide up to 24 ingredients."));
    }
    for ingredient in &mut recipe.ingredients {
        *ingredient = line(
            ingredient,
            96,
            "Each ingredient must have 1 to 96 characters.",
        )?;
    }
    for step in &mut recipe.steps {
        *step = line(step, 240, "Each instruction must have 1 to 240 characters.")?;
    }
    Ok(())
}

/// Return the next validated snapshot and whether to commit it.
/// # Errors
/// Rejects an invalid request or stored snapshot without changing storage.
#[doc(hidden)]
pub fn apply_recipe(
    input: ManageRecipeInput,
    current: Option<RecipeResult>,
) -> Result<(Output<RecipeResult>, bool), ToolError> {
    let action = input.action.as_str();
    if action != "go_to" && input.step.is_some() {
        return Err(invalid("Use step only with go_to."));
    }
    let mut recipe = if action == "create" {
        RecipeResult {
            title: input.title.unwrap_or_default(),
            servings: input.servings,
            steps: input.steps.unwrap_or_default(),
            ingredients: input.ingredients.unwrap_or_default(),
            step: 1,
            showing_ingredients: false,
        }
    } else {
        if input.title.is_some()
            || input.servings.is_some()
            || input.ingredients.is_some()
            || input.steps.is_some()
        {
            return Err(invalid("Only create accepts recipe content."));
        }
        current.ok_or_else(|| invalid("No active recipe. Ask which recipe to use."))?
    };
    validate(&mut recipe)?;
    match action {
        "status" | "show" | "create" => (),
        "ingredients" => {
            if recipe.ingredients.is_empty() {
                return Err(invalid("This recipe has no ingredient list."));
            }
            recipe.showing_ingredients = true;
        }
        "next" | "previous" | "resume" | "go_to" => {
            recipe.showing_ingredients = false;
            recipe.step = match action {
                "next" => (recipe.step + 1).min(recipe.steps.len()),
                "previous" => recipe.step.saturating_sub(1).max(1),
                "go_to" => input
                    .step
                    .filter(|v| (1..=recipe.steps.len()).contains(v))
                    .ok_or_else(|| invalid("Choose an existing step number, starting at 1."))?,
                _ => recipe.step,
            };
        }
        _ => return Err(invalid("Unknown recipe action.")),
    }
    let text = serde_json::to_string(&recipe).map_err(|_| invalid("Invalid recipe."))?;
    Ok((
        Output::new(recipe, text),
        !matches!(action, "show" | "status"),
    ))
}
