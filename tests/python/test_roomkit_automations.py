"""A RoomKit model call never saves or runs an automation."""

import json
import unittest

from roomkit.core.exceptions import ToolRefusedError
from roomkit_tools import AutomationTool, ManageAutomations
from roomkit_tools.automations import MemoryAutomationStore
from test_automations import CREATE, SKILLS


class AutomationAdapter(unittest.IsolatedAsyncioTestCase):
    async def test_handler_proposes_with_no_authority_to_commit(self):
        store = MemoryAutomationStore()
        adapter = ManageAutomations(AutomationTool(skills=SKILLS, store=store))
        self.assertNotIn("changes_state", adapter.definition)
        name = "manage_automations"
        proposal = json.loads(await adapter.handler(name, CREATE))
        self.assertTrue(proposal["approval_required"])
        self.assertIn("Pending local approval", proposal["instruction"])
        with self.assertRaises(ToolRefusedError):
            await adapter.handler(name, CREATE | {"allowed_tools": ["send_mail"]})
        with self.assertRaises(ToolRefusedError):
            await adapter.handler(name, {"action": "commit", "proposal": proposal})
        self.assertEqual(store.entries(), [])
