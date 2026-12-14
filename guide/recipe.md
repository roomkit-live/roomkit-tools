# Guided recipes

Use `manage_recipe` to navigate one recipe supplied by a user or an assistant.
It works offline. The host chooses the storage backend and the scope of the
recipe. Model arguments cannot choose a store or another conversation.

| Action | Effect |
| --- | --- |
| `create` | Replace the recipe and start at step 1. Supply the title, steps and optional ingredients and servings. |
| `status` | Read the latest progress without changing the display. |
| `show` | Read the same snapshot for the host to redisplay. |
| `ingredients` | Open the ingredients and remember the current step. |
| `resume` | Return to that instruction. |
| `next`, `previous` | Move one instruction, stopping at the first or last step. |
| `go_to` | Select an existing one-based `step`. |

Provide 1 to 24 short steps of at most 240 characters each. The title and
each of the optional 24 ingredient lines can use up to 96 characters. Include
quantities in the text. The optional `servings` field accepts 1 to 1000.
Changing this number does not rescale the quantities. No action starts
timers or controls appliances.

## Python

```python
from roomkit_tools import ManageRecipe, RecipeTool
from roomkit_tools.recipe import MemoryRecipeBackend

tool = RecipeTool(backend=MemoryRecipeBackend())
await tool.manage_recipe(
    "create",
    title="Mint tea",
    servings=2,
    ingredients=["2 sprigs of mint", "500 ml hot water"],
    steps=["Place mint in a pot.", "Pour in the water and steep."],
)
result = await tool.manage_recipe("next")
assert result["data"]["step"] == 2
adapter = ManageRecipe(tool)
```

## Rust

```rust
use roomkit_tools_recipe::{ManageRecipeInput, MemoryRecipeBackend, RecipeTool};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

let tool = RecipeTool::new(Arc::new(MemoryRecipeBackend::new()));
let mut input = ManageRecipeInput::new("create");
input.title = Some("Mint tea".into());
input.steps = Some(vec!["Place mint in a pot.".into(), "Pour and steep.".into()]);
let result = tool.manage_recipe(input, &CancellationToken::new()).await?;
assert_eq!(result.data.step, 1);
```

## Storage and display

Supply a `RecipeBackend` with synchronous `load` and `save` operations
for fast local storage. The snapshot contains `title`, `servings`,
`ingredients`, `steps`, `step` and `showing_ingredients`. Return no snapshot
when the recipe expires. Each follow-up reads fresh state, including changes
made by touch. The host should replace the entire snapshot atomically and
leave the old one intact if a save fails. Invalid input never reaches save.

Bind one tool to each conversation. Share clones in Rust or use one Python
event loop. For a display, render successful updates, reopen the current
card on `show` and leave it alone on `status`. Treat content as untrusted
plain text. Only send it to a model authorized for this conversation.
