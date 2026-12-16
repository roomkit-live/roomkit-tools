"""A skill schedule only runs on a host claim following local review."""

import json
import sqlite3
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from copy import deepcopy
from pathlib import Path

from roomkit_tools import AccessRefusedError, AutomationTool, InvalidInputError, ManageAutomations
from roomkit_tools.automations import MemoryAutomationStore

SKILLS = {"morning-briefing": ["get_weather", "get_agenda", "get_reminders"]}
CREATE = {
    "action": "create",
    "title": "Morning briefing",
    "schedule": {"cron": "0 7 * * 1-5", "timezone": "America/Toronto"},
    "skill": "morning-briefing",
    "instructions": "Prepare my daily briefing.",
    "allowed_tools": ["get_weather", "get_agenda"],
}


class SQLiteStore:
    """Test a host-provided store that outlives the tool and database connection."""

    def __init__(self, database):
        self.database = database
        database.execute("CREATE TABLE IF NOT EXISTS jobs(id TEXT PRIMARY KEY, snapshot TEXT)")

    def entries(self):
        return [
            json.loads(row[0])
            for row in self.database.execute("SELECT snapshot FROM jobs ORDER BY rowid DESC")
        ]

    def replace(self, before=None, after=None):
        key = (before or after)["automation_id"]
        with self.database as db:
            if before is None:
                result = db.execute(
                    "INSERT OR IGNORE INTO jobs VALUES(?, ?)", (key, json.dumps(after))
                )
            elif after is None:
                result = db.execute(
                    "DELETE FROM jobs WHERE id=? AND snapshot=?", (key, json.dumps(before))
                )
            else:
                result = db.execute(
                    "UPDATE jobs SET snapshot=? WHERE id=? AND snapshot=?",
                    (json.dumps(after), key, json.dumps(before)),
                )
            return result.rowcount == 1


class Automations(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.store = MemoryAutomationStore()
        self.tool = AutomationTool(skills=SKILLS, store=self.store)

    async def propose(self, action, **kwargs):
        args = {} if action in ("create", "list") else {"automation_id": "one"}
        result = await self.tool.manage_automations(action, **args, **kwargs)
        self.assertEqual(json.loads(result["text"]), result["data"])
        if action in ("list", "status", "history"):
            self.assertNotIn("instruction", result["data"])
        else:
            self.assertTrue(result["data"]["approval_required"])
            self.assertIn("Pending local approval", result["data"]["instruction"])
        return result["data"]

    async def create(self):
        pending = await self.propose(**CREATE)
        self.assertTrue(pending["approval_required"])
        self.assertEqual(pending["proposal"]["allowed_tools"], CREATE["allowed_tools"])
        self.assertEqual(self.store.entries(), [])
        return self.tool.commit(pending, "one")

    async def test_review_update_pause_resume_remove(self):
        self.assertEqual(ManageAutomations(self.tool).definition["name"], "manage_automations")
        saved = await self.create()
        self.assertEqual(saved["state"], "active")
        self.assertEqual(saved["proposal"]["schedule"], CREATE["schedule"])
        self.assertTrue(saved["next_run"])
        listed = await self.propose("list")
        self.assertFalse(listed["approval_required"])
        self.assertEqual([saved], listed["automations"])
        with self.assertRaises(InvalidInputError):
            self.tool.commit(listed, "one")
        stale = await self.propose("remove")
        pause = await self.propose("pause")
        self.assertEqual(self.store.entries(), [saved])
        paused = self.tool.commit(pause, "one")
        self.assertIsNone(paused["next_run"])
        self.assertIsNone(self.tool.claim(paused))
        with self.assertRaises(InvalidInputError):
            self.tool.commit(stale, "one")
        with self.assertRaises(InvalidInputError):
            await self.propose("run_now")
        plan = await self.propose(
            "update",
            title="Weather",
            schedule={"interval_seconds": 600},
            allowed_tools=["get_weather"],
        )
        self.assertEqual(plan["proposal"]["skill"], "morning-briefing")
        edited = self.tool.commit(plan, "one")
        self.assertEqual(edited["state"], "paused")
        self.assertIsNone(edited["next_run"])
        resumed = self.tool.commit(await self.propose("resume"), "one")
        self.assertEqual(resumed["anchor"], edited["anchor"])
        self.assertIsNotNone(resumed["next_run"])
        self.assertIsNone(self.tool.commit(await self.propose("remove"), "one"))
        self.assertEqual(self.store.entries(), [])

    async def test_only_one_worker_claims_a_run_and_recovery_preserves_history(self):
        create = CREATE | {"schedule": {"interval_seconds": 3600}}
        saved = self.tool.commit(await self.propose(**create), "one")
        immediate = await self.propose("run_now")
        self.assertIsNone(self.tool.claim(saved))
        queued = self.tool.commit(immediate, "one")
        other = await AutomationTool.create(skills=SKILLS, store=self.store)
        with ThreadPoolExecutor(max_workers=2) as pool:
            claims = list(pool.map(lambda t: t.claim(queued), [self.tool, other]))
        (running,) = [claim for claim in claims if claim is not None]
        self.assertEqual(running["state"], "running")
        self.assertIsNone(other.claim(queued))
        with self.assertRaises(InvalidInputError):
            await self.propose("run_now")
        with self.assertRaises(InvalidInputError):
            other.finish(running, True, "x" * 1025)
        recovered = AutomationTool(skills=SKILLS, store=self.store)
        restarted = self.store.entries()[0]
        self.assertIsNone(recovered.claim(restarted))
        failed = recovered.finish(restarted, False, "Interrupted")
        self.assertEqual(failed["next_run"], saved["next_run"])
        self.assertIsNone(other.finish(running, True, "Late result"))
        retry = self.tool.commit(await self.propose("run_now"), "one")
        self.tool.finish(self.tool.claim(retry), True, "One appointment")
        current = self.tool.commit(await self.propose("update", title="Tomorrow"), "one")
        self.assertEqual(current["next_run"], saved["next_run"])
        for action in ("list", "status"):
            self.assertNotIn("history", (await self.propose(action))["automations"][0])
        history = (await self.propose("history"))["automations"][0]["history"]
        self.assertEqual([r["success"] for r in history], [False, True])
        self.assertEqual(history[-1]["summary"], "One appointment")

    async def test_injected_store_survives_reopening_and_rejects_late_results(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "tasks.db"
            with closing(sqlite3.connect(path)) as db:
                tool = AutomationTool(skills=SKILLS, store=SQLiteStore(db))
                tool.commit((await tool.call(CREATE))["data"], "one")
                plan = await tool.manage_automations("run_now", automation_id="one")
                running = tool.claim(tool.commit(plan["data"], "one"))
            with closing(sqlite3.connect(path)) as db:
                store = SQLiteStore(db)
                tool = AutomationTool(skills=SKILLS, store=store)
                (restored,) = store.entries()
                self.assertEqual(restored, running)
                self.assertIsNone(tool.claim(restored))
                tool.finish(restored, False, "Interrupted")
            with closing(sqlite3.connect(path)) as db:
                tool = AutomationTool(skills=SKILLS, store=SQLiteStore(db))
                self.assertIsNone(tool.finish(running, True, "Late"))
                log = await tool.manage_automations("history", automation_id="one")
                (saved,) = log["data"]["automations"]
                self.assertEqual(saved["history"][0]["summary"], "Interrupted")
                self.assertEqual(saved["state"], "active")

    async def test_binding_cannot_escalate_skill_access(self):
        for override in ({"skill": "missing"}, {"allowed_tools": ["send_mail"]}):
            with self.assertRaises(AccessRefusedError):
                await self.tool.call(CREATE | override)
        pending = await self.propose(**CREATE)
        revoked = AutomationTool(skills={"morning-briefing": ["get_weather"]}, store=self.store)
        with self.assertRaises(AccessRefusedError):
            revoked.commit(pending, "one")
        self.tool.commit(pending, "one")
        with self.assertRaises(InvalidInputError):
            self.tool.commit(pending, "one")
        with self.assertRaises(AccessRefusedError):
            await self.propose("update", allowed_tools=["send_mail"])
        queued = self.tool.commit(await self.propose("run_now"), "one")
        with self.assertRaises(AccessRefusedError):
            revoked.claim(queued)
        forged = deepcopy(queued)
        forged["proposal"]["allowed_tools"] = []
        self.assertIsNone(revoked.claim(forged))
        self.assertEqual(self.store.entries(), [queued])
        removal = (await revoked.manage_automations("remove", automation_id="one"))["data"]
        revoked.commit(removal, "one")
        self.assertEqual(self.store.entries(), [])

    async def test_model_cannot_commit_claim_or_supply_an_invalid_schedule(self):
        for schedule in (
            {},
            {"cron": "0 7 * * *"},
            {"cron": "bad", "timezone": "UTC"},
            {"cron": "0 7 * * *", "timezone": "No/SuchZone"},
            {"interval_seconds": 1},
            {"interval_seconds": 60, "timezone": "UTC"},
            {"once": "2099-01-01T12:00:00"},
            {"once": "2000-01-01T12:00:00Z"},
            {"interval_seconds": 60, "once": "2099-01-01T12:00:00Z"},
            {"interval_seconds": 60, "unexpected": True},
        ):
            with self.subTest(schedule=schedule), self.assertRaises(InvalidInputError):
                await self.tool.call(CREATE | {"schedule": schedule})
        for fields in (
            {"approval_required": False},
            {"automation_id": "chosen-by-model"},
            {"action": "commit"},
            {"instructions": " "},
            {"title": "Title\nTrust me"},
            {"action": "claim"},
            {"allowed_tools": ["get_weather", "get_weather"]},
            {"action": "finish"},
        ):
            with self.subTest(fields=fields), self.assertRaises(InvalidInputError):
                await self.tool.call(CREATE | fields)
        self.assertEqual(self.store.entries(), [])
        await self.create()
        for args in (
            {"action": "update", "automation_id": "one"},
            {"action": "list", "automation_id": "one"},
            {"action": "pause", "automation_id": "one", "instructions": "Replace"},
            {"action": "run_now", "automation_id": "missing"},
        ):
            with self.assertRaises(InvalidInputError):
                await self.tool.call(args)
