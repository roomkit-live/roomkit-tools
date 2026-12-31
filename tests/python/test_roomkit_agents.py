"""Exercise real RoomKit orchestration, scoped tools and resource ownership."""

import asyncio
import json
import unittest
from types import ModuleType
from unittest.mock import patch

from roomkit import (
    AIChannel,
    ChannelCategory,
    HookExecution,
    HookTrigger,
    RoomKit,
    WebSocketChannel,
)
from roomkit.core.exceptions import ToolRefusedError
from roomkit.providers.ai import AIResponse, MockAIProvider
from roomkit.tools.context import ToolCallContext, tool_turn_context
from roomkit_helpers import served
from roomkit_tools import (
    AccessRefusedError,
    AgentFollowupTool,
    AgentScope,
    AgentSendTool,
    CancelTask,
    CancelTaskTool,
    DelegateTask,
    DelegateTaskTool,
    LimitExceededError,
    TaskStatus,
    TaskStatusTool,
)
from roomkit_tools.roomkit_agents import AgentConfig, RoomKitAgentBackend


def bounded(test):
    async def run(self):
        async with asyncio.timeout(20):
            await test(self)

    return run


class Worker(MockAIProvider):
    def __init__(self, gate=None, answer="Observed result"):
        super().__init__()
        self.gate = gate
        self.entered = asyncio.Event()
        self.closed = 0
        self.answer = answer

    async def generate(self, context):
        self.calls.append(context)
        self.entered.set()
        if self.gate is not None:
            await self.gate.wait()
        return AIResponse(content=self.answer)

    async def close(self):
        self.closed += 1


class RoomKitAgentTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.kit = RoomKit()
        await self.kit.create_room(room_id="parent")
        self.speaker = Worker(answer="The worker reported its result.")
        self.kit.register_channel(AIChannel("assistant", provider=self.speaker))
        await self.kit.attach_channel("parent", "assistant", category=ChannelCategory.INTELLIGENCE)
        user = WebSocketChannel("user")

        async def receive(connection, event):
            pass

        user.register_connection("console", receive, room_id="parent")
        self.kit.register_channel(user)
        await self.kit.attach_channel("parent", "user")
        self.scope = AgentScope("parent", "assistant")
        self.backends = []
        self.workers = []
        self.events = []

        @self.kit.hook(HookTrigger.AFTER_BROADCAST, execution=HookExecution.ASYNC)
        async def observe(event, context):
            self.events.append(event)

    async def asyncTearDown(self):
        async with asyncio.timeout(20):
            for backend in self.backends:
                await backend.aclose()
            await self.kit.close()

    def config(self, gate=None, answer="Observed result"):
        def create():
            worker = Worker(gate, answer)
            self.workers.append(worker)
            return worker

        return AgentConfig(provider_factory=create, system_prompt="Read only.")

    def backend(self, **options):
        backend = RoomKitAgentBackend(self.kit, scope=self.scope, **options)
        self.backends.append(backend)
        return backend

    async def launch(self, backend, profile="reader"):
        return (
            await DelegateTaskTool(backend).call(
                {"profile": profile, "task": "Inspect the source"}, scope=self.scope
            )
        )["data"]

    def test_older_sdk_is_rejected_before_starting_a_worker(self):
        with patch.dict("sys.modules", {"roomkit.tasks": ModuleType("roomkit.tasks")}):
            with self.assertRaisesRegex(ImportError, "deliver_task_result"):
                self.backend(profiles={"reader": self.config()})
        self.assertEqual(self.workers, [])

    @bounded
    async def test_static_profiles_make_distinct_instances_and_relay_then_release(self):
        gate = asyncio.Event()
        profiles = {"reader": self.config(gate)}
        backend = self.backend(profiles=profiles)
        profiles.clear()  # Captured catalogue, unaffected by host dictionary mutations.
        first, second = await asyncio.gather(self.launch(backend), self.launch(backend))
        self.assertNotEqual(first["task_id"], second["task_id"])
        self.assertNotEqual(first["agent_id"], second["agent_id"])
        self.assertEqual(first["profile"], second["profile"])
        with self.assertRaises(LimitExceededError):
            await self.launch(backend)
        gate.set()
        for task in (first, second):
            result = await backend.wait(task["task_id"])
            self.assertEqual(result["status"], "completed")
            self.assertEqual(result["delivery"], "delivered")
            self.assertIsNotNone(self.kit.get_channel(task["agent_id"]))
            self.assertTrue(result["agent_available"])
        self.assertEqual([w.closed for w in self.workers], [0, 0])
        await backend.aclose()
        self.assertEqual([w.closed for w in self.workers], [1, 1])
        self.assertEqual(len(self.speaker.calls), 2)
        replies = [e for e in self.events if e.source.channel_id == "assistant" and e.responds_to]
        self.assertEqual(len(replies), 2)

    @bounded
    async def test_dynamic_resolver_gets_trusted_scope_once_and_rechecks_profile(self):
        requests = []

        async def resolve(request):
            requests.append(request)
            return self.config(answer=request.profile)

        backend = self.backend(resolver=resolve, allowed_profiles=("reader", "reviewer"))
        tool = DelegateTask(DelegateTaskTool(backend))
        self.assertEqual(
            tool.definition["parameters"]["properties"]["profile"]["enum"], ["reader", "reviewer"]
        )
        with self.assertRaises(AccessRefusedError):
            await self.launch(backend, "admin")
        for profile in ("reader", "reviewer"):
            receipt = await self.launch(backend, profile)
            result = await backend.wait(receipt["task_id"])
            self.assertEqual(result["result"], profile)
        self.assertEqual(len(requests), 2)
        self.assertTrue(all(request.scope == self.scope for request in requests))

    @bounded
    async def test_scoping_handler_context_and_idempotent_cancellation(self):
        backend = self.backend(profiles={"reader": self.config(asyncio.Event())})
        receipt = await self.launch(backend)
        await self.workers[0].entered.wait()
        for scope in (AgentScope("other", "assistant"), AgentScope("parent", "other")):
            for tool, args in (
                (TaskStatusTool(backend), {}),
                (CancelTaskTool(backend), {"task_id": receipt["task_id"]}),
                (DelegateTaskTool(backend), {"profile": "reader", "task": "read"}),
            ):
                with self.assertRaises(AccessRefusedError):
                    await tool.call(args, scope=scope)
        with self.assertRaises(ToolRefusedError):
            await TaskStatus(TaskStatusTool(backend)).handler("task_status", {})
        with tool_turn_context(
            room_id="parent",
            actor_id="user",
            call=ToolCallContext(room_id="parent", channel_id="assistant"),
        ):
            _, status = await served(TaskStatus(TaskStatusTool(backend)).handler, "task_status", {})
            self.assertEqual(status["tasks"][0]["task_id"], receipt["task_id"])
            _, cancelled = await served(
                CancelTask(CancelTaskTool(backend)).handler,
                "cancel_task",
                {"task_id": receipt["task_id"]},
            )
        self.assertTrue(cancelled["cancelled"])
        self.assertEqual(cancelled["task"]["status"], "cancelled")
        self.assertEqual(cancelled["task"]["delivery"], "suppressed")
        self.assertEqual(self.speaker.calls, [])
        again = await backend.cancel(self.scope, task_id=receipt["task_id"])
        self.assertFalse(again["cancelled"])
        self.assertEqual(self.workers[0].closed, 0)
        await backend.aclose()
        self.assertEqual(self.workers[0].closed, 1)

    @bounded
    async def test_resolver_failure_releases_capacity_and_close_cancels_resolution(self):
        entered, release = asyncio.Event(), asyncio.Event()
        requests = []

        async def resolve(request):
            requests.append(request)
            if len(requests) == 1:
                raise ValueError("configuration unavailable")
            entered.set()
            await release.wait()
            return self.config()

        backend = self.backend(resolver=resolve, allowed_profiles=("reader",), max_concurrent=1)
        with self.assertRaisesRegex(ValueError, "configuration unavailable"):
            await self.launch(backend)
        launch = asyncio.create_task(self.launch(backend))
        await entered.wait()
        self.assertEqual((await backend.status(self.scope))["pending_launches"], 1)
        with self.assertRaises(LimitExceededError):
            await self.launch(backend)
        await backend.aclose()
        with self.assertRaises(asyncio.CancelledError):
            await launch
        self.assertEqual(self.workers, [])
        with self.assertRaises(AccessRefusedError):
            await self.launch(backend)

    @bounded
    async def test_cancelled_launch_caller_can_recover_from_status(self):
        entered, release = asyncio.Event(), asyncio.Event()

        async def resolve(request):
            entered.set()
            await release.wait()
            return self.config(asyncio.Event())

        backend = self.backend(resolver=resolve, allowed_profiles=("reader",))
        launch = asyncio.create_task(self.launch(backend))
        await entered.wait()
        launch.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await launch
        release.set()
        # Wait on an actual lifecycle event, not a guessed task duration.
        started = asyncio.Event()

        @self.kit.hook(HookTrigger.ON_TASK_DELEGATED, execution=HookExecution.ASYNC)
        async def observe(event, context):
            started.set()

        await started.wait()
        await self.workers[0].entered.wait()
        status = await backend.status(self.scope)
        self.assertEqual(len(status["tasks"]), 1)
        await backend.aclose()
        self.assertEqual((await backend.status(self.scope))["tasks"][0]["status"], "cancelled")
        self.assertEqual(self.workers[0].closed, 1)

    @bounded
    async def test_large_results_are_clipped_and_reported(self):
        backend = self.backend(
            profiles={"reader": self.config(answer="é" * 5000)}, max_tasks=1, max_concurrent=1
        )
        receipt = await self.launch(backend)
        await backend.wait(receipt["task_id"])
        result = (await TaskStatusTool(backend).call({}, scope=self.scope))["data"]["tasks"][0]
        self.assertEqual(len(result["result"].encode()), 8192)
        self.assertTrue(result["result_truncated"])
        with self.assertRaises(LimitExceededError):
            await self.launch(backend)

    @bounded
    async def test_launch_failure_closes_provider_and_allows_retry(self):
        backend = self.backend(profiles={"reader": self.config()}, max_concurrent=1)
        with patch.object(self.kit, "delegate", side_effect=RuntimeError("submission failed")):
            with self.assertRaisesRegex(RuntimeError, "submission failed"):
                await self.launch(backend)
        self.assertEqual(self.workers[0].closed, 1)
        self.assertEqual((await backend.status(self.scope))["pending_launches"], 0)
        receipt = await self.launch(backend)
        await backend.wait(receipt["task_id"])
        self.assertEqual(self.workers[1].closed, 0)

    @bounded
    async def test_close_survives_cancelled_waiter_and_releases_all_instances(self):
        closing, release = asyncio.Event(), asyncio.Event()

        class SlowClose(Worker):
            async def close(self):
                closing.set()
                await release.wait()
                await super().close()

        workers = []

        def create():
            worker = SlowClose(asyncio.Event())
            workers.append(worker)
            return worker

        backend = self.backend(profiles={"reader": AgentConfig(create, "Read only.")})
        await self.launch(backend)
        await self.launch(backend)
        close = asyncio.create_task(backend.aclose())
        await closing.wait()
        close.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await close
        release.set()
        await backend.aclose()
        self.assertEqual([worker.closed for worker in workers], [1, 1])
        self.assertTrue(
            all(t["status"] == "cancelled" for t in (await backend.status(self.scope))["tasks"])
        )

    @bounded
    async def test_task_completion_does_not_claim_principal_reply_early(self):
        gate = asyncio.Event()
        self.speaker.gate = gate
        backend = self.backend(profiles={"reader": self.config()})
        receipt = await self.launch(backend)
        await self.speaker.entered.wait()
        observed = (await backend.status(self.scope))["tasks"][0]
        self.assertEqual(observed["status"], "completed")
        self.assertEqual(observed["delivery"], "pending")
        cancelled = await backend.cancel(self.scope, task_id=receipt["task_id"])
        self.assertFalse(cancelled["cancelled"])
        gate.set()
        self.assertEqual((await backend.wait(receipt["task_id"]))["delivery"], "delivered")

    @bounded
    async def test_resolver_deadline_do_not_create_providers(self):
        async def resolve(request):
            await asyncio.Event().wait()

        backend = self.backend(
            resolver=resolve, allowed_profiles=("reader",), resolver_timeout=0.01
        )
        with self.assertRaises(TimeoutError):
            await self.launch(backend)
        self.assertEqual(self.workers, [])
        self.assertEqual((await backend.status(self.scope))["pending_launches"], 0)

    @bounded
    async def test_unknown_tasks_and_failed_delivery_are_explicit(self):
        backend = self.backend(profiles={"reader": self.config()})
        with self.assertRaises(AccessRefusedError):
            await backend.cancel(self.scope, task_id="foreign")
        with self.assertRaises(AccessRefusedError):
            await backend.status(self.scope, task_id="foreign")
        await self.kit.detach_channel("parent", "user")
        receipt = await self.launch(backend)
        result = await backend.wait(receipt["task_id"])
        self.assertEqual(result["status"], "completed")
        self.assertEqual(result["delivery"], "failed")

    @bounded
    async def test_followup_keeps_history_instance_and_resolved_configuration(self):
        requests = []

        async def resolve(request):
            requests.append(request)
            return self.config(answer="FIRST_OBSERVATION")

        backend = self.backend(resolver=resolve, allowed_profiles=("reader",))
        first = await self.launch(backend)
        await backend.wait(first["task_id"])
        self.workers[0].answer = "SECOND_OBSERVATION"
        second = (
            await AgentFollowupTool(backend).call(
                {"agent_id": first["agent_id"], "task": "FOLLOWUP_MARKER"}, scope=self.scope
            )
        )["data"]
        self.assertNotEqual(first["task_id"], second["task_id"])
        self.assertEqual(first["agent_id"], second["agent_id"])
        self.assertEqual((await backend.wait(second["task_id"]))["result"], "SECOND_OBSERVATION")
        self.assertEqual(len(requests), 1)
        self.assertEqual(len(self.workers), 1)
        history = str(self.workers[0].calls[-1].messages)
        for marker in ("Inspect the source", "FIRST_OBSERVATION", "FOLLOWUP_MARKER"):
            self.assertIn(marker, history)
        self.assertEqual(
            len(
                {
                    e.metadata["child_room_id"]
                    for e in self.events
                    if e.metadata.get("agent_id") == first["agent_id"]
                    and "child_room_id" in e.metadata
                }
            ),
            1,
        )
        before = len(self.workers[0].calls)
        receipt = await backend.send(self.scope, agent_id=first["agent_id"], message="IDLE_MESSAGE")
        self.assertEqual(receipt["status"], "not_running")
        self.assertIsNone(receipt["message_id"])
        self.assertEqual(len(self.workers[0].calls), before)

    @bounded
    async def test_followup_busy_scope_and_exact_task_cancellation(self):
        backend = self.backend(profiles={"reader": self.config()})
        first = await self.launch(backend)
        await backend.wait(first["task_id"])
        worker = self.workers[0]
        worker.gate = asyncio.Event()
        worker.entered.clear()
        second = await backend.followup(self.scope, agent_id=first["agent_id"], task="SECOND")
        await worker.entered.wait()
        with self.assertRaises(AccessRefusedError):
            await backend.followup(self.scope, agent_id=first["agent_id"], task="BUSY")
        for tool, arguments in (
            (AgentFollowupTool(backend), {"agent_id": first["agent_id"], "task": "OTHER"}),
            (AgentSendTool(backend), {"agent_id": first["agent_id"], "message": "OTHER"}),
        ):
            with self.assertRaises(AccessRefusedError):
                await tool.call(arguments, scope=AgentScope("foreign", "assistant"))
        old = await backend.cancel(self.scope, task_id=first["task_id"])
        self.assertFalse(old["cancelled"])
        self.assertEqual(
            (await backend.status(self.scope, task_id=second["task_id"]))["tasks"][0]["status"],
            "running",
        )
        cancelled = await backend.cancel(self.scope, task_id=second["task_id"])
        self.assertTrue(cancelled["cancelled"])
        self.assertEqual(cancelled["task"]["status"], "cancelled")
        worker.gate.set()
        third = await backend.followup(self.scope, agent_id=first["agent_id"], task="THIRD")
        self.assertEqual((await backend.wait(third["task_id"]))["status"], "completed")
        self.assertEqual(len(self.workers), 1)

    @bounded
    async def test_expired_session_refuses_followup_and_preserves_receipt(self):
        closed = asyncio.Event()

        class ExpiringWorker(Worker):
            async def close(self):
                await super().close()
                closed.set()

        worker = ExpiringWorker()
        backend = self.backend(
            profiles={"reader": AgentConfig(lambda: worker, "Read only.")}, idle_timeout=0.01
        )
        first = await self.launch(backend)
        await backend.wait(first["task_id"])
        await closed.wait()
        self.assertFalse((await backend.status(self.scope))["tasks"][0]["agent_available"])
        with self.assertRaisesRegex(AccessRefusedError, "expired"):
            await backend.followup(self.scope, agent_id=first["agent_id"], task="LATE")
        self.assertEqual(worker.closed, 1)

    @bounded
    async def test_send_reaches_active_loop_and_history_without_new_task(self):
        from roomkit.providers.ai import AIToolCall

        entered, release = asyncio.Event(), asyncio.Event()

        class Hold:
            definition = {
                "name": "hold",
                "description": "Pause",
                "parameters": {"type": "object", "properties": {}},
            }

            async def handler(self, name, arguments):
                entered.set()
                await release.wait()
                return "released"

        class ReadingWorker(Worker):
            async def generate(self, context):
                self.calls.append(context)
                if len(self.calls) == 1:
                    return AIResponse(
                        content="",
                        finish_reason="tool_calls",
                        tool_calls=[AIToolCall(id="pause", name="hold", arguments={})],
                    )
                return AIResponse(content="OBSERVED")

        worker = ReadingWorker()
        backend = self.backend(
            profiles={"reader": AgentConfig(lambda: worker, "Read only.", lambda: [Hold()])},
            max_messages=1,
        )
        first = await self.launch(backend)
        await entered.wait()
        # Must return while the worker's tool is still blocked.
        async with asyncio.timeout(2):
            sent = (
                await AgentSendTool(backend).call(
                    {"agent_id": first["agent_id"], "message": "CLARIFICATION_MARKER"},
                    scope=self.scope,
                )
            )["data"]
        self.assertEqual(sent["status"], "queued")
        self.assertTrue(sent["history_recorded"])
        self.assertEqual(sent["task_id"], first["task_id"])
        self.assertEqual(len(worker.calls), 1)
        self.assertEqual(len((await backend.status(self.scope))["tasks"]), 1)
        with self.assertRaises(LimitExceededError):
            await backend.send(self.scope, agent_id=first["agent_id"], message="TOO_MANY")
        release.set()
        await backend.wait(first["task_id"])
        self.assertIn("CLARIFICATION_MARKER", str(worker.calls[-1].messages))
        second = await backend.followup(self.scope, agent_id=first["agent_id"], task="RECALL")
        await backend.wait(second["task_id"])
        self.assertIn("CLARIFICATION_MARKER", str(worker.calls[-1].messages))

    @bounded
    async def test_principal_can_followup_during_result_relay(self):
        backend = self.backend(profiles={"reader": self.config()})
        original = self.speaker.generate
        followups = []

        async def react(context):
            if not followups:
                record = (await backend.status(self.scope))["tasks"][0]
                followups.append(
                    await backend.followup(
                        self.scope, agent_id=record["agent_id"], task="One continuation"
                    )
                )
            return await original(context)

        self.speaker.generate = react
        first = await self.launch(backend)
        await backend.wait(first["task_id"])
        await backend.wait(followups[0]["task_id"])
        self.assertEqual(len(self.workers[0].calls), 2)
        self.assertEqual(len(self.speaker.calls), 2)

    @bounded
    async def test_send_reports_partial_history_failure_and_close_owns_inflight_message(self):
        from types import SimpleNamespace

        backend = self.backend(profiles={"reader": self.config(asyncio.Event())})
        first = await self.launch(backend)
        await self.workers[0].entered.wait()
        agent = first["agent_id"]
        with patch.object(self.kit, "steer", return_value=1):
            with patch.object(self.kit, "post", side_effect=RuntimeError("store unavailable")):
                sent = await backend.send(self.scope, agent_id=agent, message="ACCEPTED")
            self.assertEqual(sent["status"], "queued")
            self.assertFalse(sent["history_recorded"])
            with patch.object(self.kit, "post", return_value=SimpleNamespace(status="blocked")):
                sent = await backend.send(self.scope, agent_id=agent, message="BLOCKED_HISTORY")
            self.assertFalse(sent["history_recorded"])
            entered, release = asyncio.Event(), asyncio.Event()

            async def delayed_post(*args, **kwargs):
                entered.set()
                await release.wait()
                return SimpleNamespace(status="delivered")

            with patch.object(self.kit, "post", side_effect=delayed_post):
                caller = asyncio.create_task(
                    backend.send(self.scope, agent_id=agent, message="OWNED")
                )
                await entered.wait()
                caller.cancel()
                with self.assertRaises(asyncio.CancelledError):
                    await caller
                close = asyncio.create_task(backend.aclose())
                release.set()
                await close
            self.assertEqual(self.workers[0].closed, 1)
            self.assertEqual((await backend.status(self.scope))["tasks"][0]["status"], "cancelled")

    @bounded
    async def test_failed_followup_submission_preserves_idle_instance_and_task_bound(self):
        backend = self.backend(profiles={"reader": self.config()}, max_tasks=3)
        first = await self.launch(backend)
        await backend.wait(first["task_id"])
        with patch.object(self.kit.task_runner, "submit", side_effect=RuntimeError("unavailable")):
            with self.assertRaisesRegex(RuntimeError, "unavailable"):
                await backend.followup(
                    self.scope, agent_id=first["agent_id"], task="Failed admission"
                )
        records = (await backend.status(self.scope))["tasks"]
        self.assertEqual(records[-1]["status"], "failed")
        self.assertTrue(records[-1]["agent_available"])
        await backend.wait(records[-1]["task_id"])
        third = await backend.followup(self.scope, agent_id=first["agent_id"], task="Retry")
        self.assertEqual((await backend.wait(third["task_id"]))["status"], "completed")
        with self.assertRaises(LimitExceededError):
            await backend.followup(self.scope, agent_id=first["agent_id"], task="Over capacity")

    @bounded
    async def test_close_immediately_after_followup_reservation_settles_waiters(self):
        backend = self.backend(profiles={"reader": self.config()})
        first = await self.launch(backend)
        await backend.wait(first["task_id"])
        entered = asyncio.Event()

        async def unaccepted(*args, **kwargs):
            entered.set()
            await asyncio.Event().wait()

        with patch.object(self.kit.task_runner, "submit", side_effect=unaccepted):
            launch = asyncio.create_task(
                backend.followup(self.scope, agent_id=first["agent_id"], task="Never accepted")
            )
            await entered.wait()
            await backend.aclose()
            with self.assertRaises(asyncio.CancelledError):
                await launch
        records = (await backend.status(self.scope))["tasks"]
        last = await backend.wait(records[-1]["task_id"])
        self.assertNotEqual(last["status"], "running")
        self.assertFalse(last["agent_available"])
        self.assertEqual(self.workers[0].closed, 1)

    @bounded
    async def test_mistyped_agent_id_is_refused_without_replacing_available_instance(self):
        gate = asyncio.Event()
        backend = self.backend(profiles={"reader": self.config(gate)})
        first = await self.launch(backend)
        await self.workers[0].entered.wait()
        actual = first["agent_id"]
        typo = actual[:-3] + actual[-1:]
        before = await backend.status(self.scope)
        for tool, arguments in (
            (AgentFollowupTool(backend), {"agent_id": typo, "task": "Continue"}),
            (AgentSendTool(backend), {"agent_id": typo, "message": "Clarify"}),
        ):
            with self.assertRaises(AccessRefusedError) as error:
                await tool.call(arguments, scope=self.scope)
            diagnostic = str(error.exception)
            self.assertIn(json.dumps(typo), diagnostic)
            self.assertIn(json.dumps(actual), diagnostic)
            self.assertIn("not evidence that an agent expired", diagnostic)
            self.assertIn("Copy agent_id exactly from task_status", diagnostic)
            self.assertEqual(await backend.status(self.scope), before)
        self.assertEqual(len(self.workers[0].calls), 1)
        gate.set()
        await backend.wait(first["task_id"])
        with self.assertRaises(AccessRefusedError):
            await backend.followup(self.scope, agent_id=typo, task="Still the same typo")
        current = (await TaskStatusTool(backend).call({}, scope=self.scope))["data"]["tasks"][0]
        self.assertTrue(current["agent_available"])
        second = (
            await AgentFollowupTool(backend).call(
                {"agent_id": current["agent_id"], "task": "Continue with the exact ID"},
                scope=self.scope,
            )
        )["data"]
        self.assertEqual(second["agent_id"], actual)
        self.assertNotEqual(second["task_id"], first["task_id"])
        self.assertEqual((await backend.wait(second["task_id"]))["status"], "completed")
        self.assertEqual(len(self.workers), 1)
        self.assertEqual(len(self.workers[0].calls), 2)

    @bounded
    async def test_unknown_agent_hints_do_not_disclose_ids_to_foreign_scopes(self):
        backend = self.backend(profiles={"reader": self.config()})
        first = await self.launch(backend)
        await backend.wait(first["task_id"])
        for scope in (AgentScope("other-room", "assistant"), AgentScope("parent", "other-agent")):
            for tool, arguments in (
                (AgentFollowupTool(backend), {"agent_id": "unknown", "task": "Continue"}),
                (AgentSendTool(backend), {"agent_id": "unknown", "message": "Clarify"}),
            ):
                with self.assertRaises(AccessRefusedError) as error:
                    await tool.call(arguments, scope=scope)
                self.assertNotIn(first["agent_id"], str(error.exception))
                self.assertNotIn("Known agent_ids", str(error.exception))
        self.assertEqual(len((await backend.status(self.scope))["tasks"]), 1)
