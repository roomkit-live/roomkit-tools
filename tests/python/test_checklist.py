"""A host can save and restore one independent list per conversation."""

import json
import unittest

from roomkit_tools import ChecklistTool, InvalidInputError
from roomkit_tools.roomkit import ManageChecklist


class ChecklistTests(unittest.IsolatedAsyncioTestCase):
    async def test_host_snapshot(self):
        tool = await ChecklistTool.create()
        definition = ManageChecklist(tool).definition
        self.assertEqual(definition["name"], "manage_checklist")
        self.assertTrue(definition["changes_state"])
        self.assertEqual(set(definition["parameters"]["properties"]), {"action", "title", "labels"})
        await tool.manage_checklist("create", title="Trip", labels=["Shoes", "Map"])
        result = await tool.manage_checklist("check", labels=[" map "])
        self.assertEqual(json.loads(result["text"]), result["data"])
        restored = ChecklistTool(initial=result["data"])
        await tool.manage_checklist("remove", labels=["Map"])
        items = (await restored.call({"action": "show"}))["data"]["items"]
        self.assertEqual(items[1], {"label": "Map", "checked": True})
        with self.assertRaises(InvalidInputError):
            await ChecklistTool().manage_checklist("status")

    async def test_invalid_edits(self):
        tool = ChecklistTool()
        for args in (
            {"path": "x"},
            {"room_id": "x"},
            {"title": "x"},
            {"labels": [""]},
            {"labels": ["x" * 97]},
            {"labels": ["x"] * 19},
        ):
            with self.assertRaises(InvalidInputError):
                await tool.call({"action": "create", "title": "Trip", **args})
        with self.assertRaises(InvalidInputError):
            ChecklistTool(
                initial={"title": "Trip", "items": [{"label": "Bag", "checked": False}] * 2}
            )

    async def test_french_labels(self):
        tool = ChecklistTool()
        await tool.manage_checklist("create", title="Courses", labels=["Café", "Jus d’orange"])
        result = await tool.manage_checklist("check", labels=["cafe\u0301", "jus d'orange"])
        self.assertEqual(result["data"]["changed"], 2)
