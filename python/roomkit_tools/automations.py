"""Skill-based schedules. Only the host may approve changes, claim work and record results."""

from __future__ import annotations

import json
from copy import deepcopy
from threading import Lock
from typing import Any, Protocol, Self

from . import _native

_contract = _native._AutomationContract
_Row = dict[str, Any]


class AutomationStore(Protocol):
    """One private scope. Return snapshots and compare the whole record atomically."""

    def entries(self) -> list[_Row]: ...
    def replace(self, before: _Row | None = None, after: _Row | None = None) -> bool:
        """Insert or delete on absence of before or after. Return False on conflict."""
        ...


class MemoryAutomationStore:
    """Host-owned storage for one process."""

    def __init__(self) -> None:
        self._rows: dict[str, _Row] = {}
        self._lock = Lock()

    def entries(self) -> list[_Row]:
        with self._lock:
            return deepcopy(list(reversed(self._rows.values())))

    def replace(self, before: _Row | None = None, after: _Row | None = None) -> bool:
        row = before if before is not None else after
        if row is None:
            return False
        key = row["automation_id"]
        with self._lock:
            if self._rows.get(key) != before or (
                after is not None and after["automation_id"] != key
            ):
                return False
            if after is None:
                del self._rows[key]
            else:
                self._rows[key] = deepcopy(after)
            return True


class AutomationTool:
    """The host binds enabled skills and their permitted tool names to a private store."""

    def __init__(self, *, skills: dict[str, list[str]], store: AutomationStore) -> None:
        self._skills = json.dumps(skills)
        self._store = store

    @classmethod
    async def create(cls, *, skills: dict[str, list[str]], store: AutomationStore) -> Self:
        return cls(skills=skills, store=store)

    @staticmethod
    def definition() -> dict[str, Any]:
        return json.loads(_contract.definition_json())

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Read or propose. This method has no authority to schedule or execute."""
        rows = [] if arguments.get("action") == "create" else self._store.entries()
        text = _contract.plan(
            self._skills, json.dumps(arguments, allow_nan=False), json.dumps(rows)
        )
        return {"data": json.loads(text), "text": text}

    async def manage_automations(
        self,
        action: str,
        *,
        automation_id: str | None = None,
        title: str | None = None,
        schedule: dict[str, Any] | None = None,
        skill: str | None = None,
        instructions: str | None = None,
        allowed_tools: list[str] | None = None,
    ) -> dict[str, Any]:
        """Request a schedule, inspect it or propose a change for local approval."""
        return await self.call(
            {
                "action": action,
                "automation_id": automation_id,
                "title": title,
                "schedule": schedule,
                "skill": skill,
                "instructions": instructions,
                "allowed_tools": allowed_tools,
            }
        )

    def commit(self, change: _Row, automation_id: str) -> _Row | None:
        """Host only. Commit the exact reviewed data. Supply a fresh ID on creation."""
        before = None
        if change.get("action") != "create":
            before = next(
                (row for row in self._store.entries() if row["automation_id"] == automation_id),
                None,
            )
        after = json.loads(
            _contract.commit(self._skills, json.dumps(change), automation_id, json.dumps(before))
        )
        if not self._store.replace(before, after):
            raise _native.InvalidInputError("Automation changed. Refresh before retrying")
        return after

    def claim(self, automation: _Row) -> _Row | None:
        """Host only. Dispatch work exclusively on a successful claim, using the returned rule."""
        before = deepcopy(automation)
        after = json.loads(_contract.claim(self._skills, json.dumps(before)))
        return after if after is not None and self._store.replace(before, after) else None

    def finish(self, running: _Row, success: bool, summary: str) -> _Row | None:
        """Host only. Record a concise result. A late or duplicate completion returns None."""
        before = deepcopy(running)
        after = json.loads(_contract.finish(json.dumps(before), success, summary))
        return after if self._store.replace(before, after) else None
