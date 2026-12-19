# Scheduled skill tasks

Use `manage_automations` to propose a scheduled task such as a weekday briefing.
For an alert on a numeric condition use [watches](watches.md).
The host decides which skills exist, supplies the store and runs the task.
The tool starts no timers, reads no skill files and has no model credentials.

## Try it locally

In a checkout, run this [guided example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/orchestration/tools/roomkit_automations.py).

```sh
uv run --no-project --with '.[roomkit]' python ../roomkit-examples/python/orchestration/tools/roomkit_automations.py --review
```

Review the schedule, change the time, request a test run, then inspect the
saved result, pause, resume and remove the task. Declining a step stops the
guided example. The demo uses memory and fixture data. Only an approved
immediate run generates a sample result. No timers outlive the process.

For conversation testing use `--live` instead, with the
[model settings](../examples/README.md#use-a-live-model). Use `/tasks` to see
the actual store. The model can request review but only terminal input can
approve a change. The model needs the user's local time, enabled skill
names and their available tools in its context. Give it access to
`manage_automations` for past results as well as scheduling.

## Propose a briefing

This example assumes the host has a skill called `morning-briefing`. Bind one
tool and one store per user. Tell the model which skills and tools are available
in that scope. Expose only `ManageAutomations(tool)` to RoomKit.

```python
from roomkit_tools import AutomationTool, ManageAutomations
from roomkit_tools.automations import MemoryAutomationStore

store = MemoryAutomationStore()
tool = AutomationTool(
    skills={"morning-briefing": ["get_weather", "get_agenda", "get_reminders"]},
    store=store,
)
adapter = ManageAutomations(tool)


async def propose():
    result = await tool.manage_automations(
        "create",
        title="Weekday briefing",
        schedule={"cron": "0 7 * * 1-5", "timezone": "America/Toronto"},
        skill="morning-briefing",
        instructions="Summarize today's weather and appointments.",
        allowed_tools=["get_weather", "get_agenda"],
    )
    return result["data"]
```

The proposal has `approval_required=True`. Display the skill, instructions,
requested tools and timing. On rejection, discard the proposal. On approval,
pass the exact reviewed object to `commit`. Keep this object in the host.
Never accept a reconstructed approval from the model.

```python
from uuid import uuid4


def approved(change):
    if change["action"] == "create":
        key = uuid4().hex
    else:
        key = change["automations"][0]["automation_id"]
    return tool.commit(change, key)
```

An update merges the supplied fields into the prior rule. Review the complete
replacement. Changes to a schedule replace all its fields. A stale approval
fails if a run or another edit has changed the record.

## Schedule and run

Pick one [schedule](event-sources.md) per task.

| Schedule | Behavior |
| --- | --- |
| `{"once":"2099-05-01T14:00:00Z"}` | One future instant with an offset. The scheduled attempt completes the task even on failure. |
| `{"interval_seconds":3600}` | At least 60 seconds. First run one interval after approval. A title edit or resume preserves the original grid. |
| `{"cron":"0 7 * * 1-5","timezone":"America/Toronto"}` | Five numeric fields, local calendar time, explicit IANA zone. |

Use `list` to obtain IDs, `status` for an individual schedule and `history`
for up to 32 recent results. All other actions require review. `pause`
cancels an unclaimed immediate request. `resume` schedules the next future
occurrence. `run_now` queues an extra run on an active task. `remove` deletes
the task and its history. Finish a running task before changing it.

When an active record is overdue or has `run_requested`, call `claim` on its
**full store snapshot**. List and status omit history. Use the next UTC
`next_run` as a wake-up time, and wake the host after changes. An overdue
record is eligible once. Finishing it skips ticks missed during the run.

```python
async def run_if_due(snapshot, execute_skill):
    running = tool.claim(snapshot)
    if running is None:
        return None
    rule = running["proposal"]
    try:
        await execute_skill(rule["skill"], rule["instructions"], rule["allowed_tools"])
    except Exception:
        tool.finish(running, False, "Could not prepare the briefing")
        raise
    return tool.finish(running, True, "Briefing saved in the conversation")
```

Bind the latest skill permissions before approval and before claiming work.
The requested tools must be a subset of the skill's current grant. Omitting
`allowed_tools` on creation grants nothing. The executor must enforce the
approved subset when dispatching calls. Provide no automation management
tool to the task itself. Store a short, user-visible summary (1–1024 characters)
and keep raw model output, secrets and diagnostic traces outside this history.

## Persistence and recovery

Implement `AutomationStore.entries()` and `replace(before, after)` to use
SQLite or another host-managed database. Return independent snapshots newest
first. Use a unique, never reused key per task. Make each replacement an
atomic comparison with the complete previous record, including the revision.
An absent previous record means insert only, an absent next record means
delete. Return false on conflict. The included memory store lasts one process.

Only a successful claim grants a worker the task. Conflicting claims and
late completions return `None`. A crash can leave a task in `running`. Once
the host establishes that the previous worker has stopped, use `finish`
with the persisted running snapshot and the known outcome. If the outcome
is unknown, record the interruption as a failure. Never automatically replay
an interrupted action that may already have produced effects.

Rust hosts use `roomkit_tools_automations::AutomationTool::new(skills, store)`
with a `BTreeMap<String, Vec<String>>` and an `Arc<dyn AutomationStore>`.
Pass `ManageAutomationsInput` and a cancellation token to `manage_automations`.
The Rust and Python adapters expose the same model contract and use the
same Rust schedule calculations, permission checks and state transitions.
