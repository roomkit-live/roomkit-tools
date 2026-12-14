# Checklists

Give each conversation a separate `ChecklistTool`. It keeps one list in
memory and performs no disk or network I/O. The host chooses the scope,
storage, retention and access rules. Never accept a storage key from the
model. Item labels and titles are user data.

In Python, save the returned `data` after successful changes and pass it to
a new tool when reopening the conversation.

```python
from roomkit_tools import ChecklistTool
from roomkit_tools.roomkit import ManageChecklist

tool = ChecklistTool()
await tool.manage_checklist("create", title="Trip", labels=["Hat", "Map"])
snapshot = (await tool.manage_checklist("check", labels=["Map"]))["data"]
restored = ChecklistTool(initial=snapshot)
adapter = ManageChecklist(restored)
```

In Rust use `roomkit_tools_checklist::ChecklistTool::new()` and
`ManageChecklistInput::new("status")` with `manage_checklist(input, &cancel)`.
Persist the output's `data` as a `ChecklistResult` and restore it with
`ChecklistTool::new().with_initial(snapshot)?`. Cloning a tool shares its
state. Serialize writes to external storage in the host.

- `create` takes a title and the complete labels array. Replacing a list
  under the same title preserves check marks on matching items.
- `add`, `remove`, `check` and `uncheck` take only the affected labels.
  Edits are atomic. An unknown target rejects the entire edit.
- `status` reads the list. `show` returns the same data for the host to
  display again. Neither action takes a title or labels.

The list holds 1 to 18 distinct items. Titles and labels are limited to
96 characters. Each result includes the title, ordered items with their
checked state, and a changed count. Tool results include the full list,
so apply the host's privacy rules when logging calls.
