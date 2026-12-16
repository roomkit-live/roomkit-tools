"""Try a scheduled briefing with fixture data. Use --review or --live to decide locally."""

import argparse
import asyncio
import json
import os
from datetime import datetime
from uuid import uuid4
from zoneinfo import ZoneInfo

from roomkit_tools import AutomationTool, ManageAutomations
from roomkit_tools.automations import MemoryAutomationStore

ZONE = "America/Toronto"
FIXTURES = {
    "get_weather": "4 °C and rain",
    "get_agenda": "Team meeting at 10:00",
    "get_reminders": "Return library books",
}


def show(task):
    if task is None:
        print("Removed.")
        return
    due = task["next_run"]
    when = datetime.fromisoformat(due).astimezone(ZoneInfo(ZONE)) if due else "none"
    print(f"{task['proposal']['title']} | {task['state']} | next run {when}")


async def review(tool, change, *, interactive):
    """Only the terminal can approve. Model replies are never interpreted as decisions."""
    before = change["automations"]
    rule = change["proposal"] or before[0]["proposal"]
    print(f"\nPending {change['action']} | {rule['title']} | {rule['skill']}")
    print(rule["instructions"])
    print("Schedule", json.dumps(rule["schedule"]))
    print("Access", ", ".join(rule["allowed_tools"]) or "none")
    if interactive and (await asyncio.to_thread(input, "Approve? [y/N] ")).strip().lower() != "y":
        print("Declined. No change.")
        return False
    key = before[0]["automation_id"] if before else uuid4().hex
    task = tool.commit(change, key)
    if task and task["run_requested"]:
        running = tool.claim(task)
        assert running is not None
        summary = " | ".join(FIXTURES[name] for name in running["proposal"]["allowed_tools"])
        task = tool.finish(running, True, summary or "No data requested")
        print("Simulated result", task["history"][-1]["summary"])
    show(task)
    return True


async def guided(tool, store, interactive):
    adapter = ManageAutomations(tool)

    async def request(action, **fields):
        before = store.entries()
        answer = await adapter.handler("manage_automations", {"action": action, **fields})
        assert store.entries() == before
        return json.loads(answer)

    create = await request(
        "create",
        title="Weekday briefing",
        skill="morning-briefing",
        instructions="Summarize the weather and today's meetings.",
        schedule={"cron": "0 7 * * 1-5", "timezone": ZONE},
        allowed_tools=["get_weather", "get_agenda"],
    )
    assert not (await request("list"))["automations"]
    if not await review(tool, create, interactive=interactive):
        assert not store.entries()
        return
    key = (await request("list"))["automations"][0]["automation_id"]
    for action in ("update", "run_now", "history", "pause", "resume", "remove"):
        update = (
            {"schedule": {"cron": "30 7 * * 1-5", "timezone": ZONE}} if action == "update" else {}
        )
        change = await request(action, automation_id=key, **update)
        if action == "history":
            runs = change["automations"][0]["history"]
            assert len(runs) == 1 and runs[0]["success"]
            print("Saved result", runs[0]["summary"])
        elif not await review(tool, change, interactive=interactive):
            return
    assert not store.entries()
    print("Verified one briefing, one saved result and removal.")


async def chat(tool, store):
    from roomkit import (
        AIChannel,
        ChannelCategory,
        HookExecution,
        HookTrigger,
        InboundMessage,
        RoomKit,
        TextContent,
        WebSocketChannel,
    )
    from roomkit.providers.vllm import VLLMConfig, create_vllm_provider

    provider = create_vllm_provider(
        VLLMConfig(
            base_url=os.environ["OPENAI_BASE_URL"],
            model=os.environ["OPENAI_MODEL"],
            api_key=os.getenv("OPENAI_API_KEY") or "none",
            timeout=120,
            max_tokens=2048,
        )
    )
    now = datetime.now(ZoneInfo(ZONE)).isoformat(timespec="minutes")
    pending = []
    async with RoomKit() as kit:
        await kit.create_room(room_id="trial")

        @kit.hook(HookTrigger.ON_TOOL_CALL, execution=HookExecution.ASYNC)
        async def observe(event, _context):
            if event.is_error:
                print("Tool error", event.result)
            elif event.structured_content:
                data = event.structured_content["data"]
                print("Tool", data["action"])
                if data["approval_required"]:
                    pending.append(data)

        async def display(_connection, event):
            if isinstance(event.content, TextContent):
                print("Assistant", event.content.body)

        user = WebSocketChannel("user")
        user.register_connection("console", display, room_id="trial")
        kit.register_channel(user)
        kit.register_channel(
            AIChannel(
                "assistant",
                provider=provider,
                tools=[ManageAutomations(tool)],
                max_tool_rounds=5,
                system_prompt=(
                    "Use manage_automations for all scheduled tasks, including running or changing "
                    "a briefing and retrieving its results. Enabled skill morning-briefing can use "
                    "get_weather, get_agenda and get_reminders. Request only the tools needed. "
                    f"Local time: {now} ({ZONE}). "
                    "Respond in the user's language."
                ),
            )
        )
        await kit.attach_channel("trial", "user")
        await kit.attach_channel("trial", "assistant", category=ChannelCategory.INTELLIGENCE)
        print("Ask for a scheduled briefing. /tasks shows saved state. Type quit to exit.")
        while True:
            message = (await asyncio.to_thread(input, "You: ")).strip()
            if message == "quit":
                return
            if message == "/tasks":
                print(json.dumps(store.entries(), indent=2, ensure_ascii=False))
                continue
            if not message:
                continue
            pending.clear()
            result = await kit.process_inbound(
                InboundMessage(
                    channel_id="user",
                    sender_id="tester",
                    content=TextContent(body=message),
                ),
                room_id="trial",
            )
            if result.error:
                print("Turn failed", result.error)
            elif len(pending) == 1:
                await review(tool, pending[0], interactive=True)
            elif pending:
                print("Multiple proposals discarded. Ask for one change at a time.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--review", action="store_true", help="Review each guided step")
    mode.add_argument("--live", action="store_true", help="Chat with a configured model")
    args = parser.parse_args()
    store = MemoryAutomationStore()
    tool = AutomationTool(skills={"morning-briefing": list(FIXTURES)}, store=store)
    print("Temporary demo. Only run_now executes a fixture. Nothing runs after exit.")
    try:
        asyncio.run(chat(tool, store) if args.live else guided(tool, store, args.review))
    except (EOFError, KeyboardInterrupt):
        pass
