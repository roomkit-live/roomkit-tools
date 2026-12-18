"""UI messages reach the host and the agent receives only a short result."""

import unittest

from roomkit.core.exceptions import ToolRefusedError, UnservedToolCallError
from roomkit.tools.context import ToolCallContext, tool_turn_context
from roomkit_tools import DismissUi, ShowUi, UiSession, UpdateUi


class RoomKitUiTests(unittest.IsolatedAsyncioTestCase):
    async def test_selected_adapters_share_one_view(self):
        session = UiSession("test")
        show, update, close = ShowUi(session), UpdateUi(session), DismissUi(session)
        for adapter in (show, update, close):
            spec = adapter.definition
            self.assertTrue(spec["changes_state"])
            self.assertEqual(spec["parameters"], UiSession.definition(spec["name"])["input_schema"])
        call = ToolCallContext(room_id="demo", channel_id="agent")
        with tool_turn_context(room_id="demo", actor_id="user", call=call):
            with self.assertRaises(UnservedToolCallError):
                await show.handler("accept_action", {})
            node = {"kind": "text", "id": "root", "text": "A"}
            text = await show.handler("show_ui", {"components": [node]})
            self.assertEqual(text, "UI open (revision 1).")
            self.assertIn("createSurface", call.structured_content["data"]["messages"][0])
            with self.assertRaises(ToolRefusedError):
                await update.handler("update_ui", {"components": [node], "revision": 0})
            await update.handler("update_ui", {"components": [node | {"text": "B"}], "revision": 1})
            self.assertIn("updateComponents", call.structured_content["data"]["messages"][0])
            await close.handler("dismiss_ui", {"revision": 2})
            self.assertIn("deleteSurface", call.structured_content["data"]["messages"][0])

    async def test_new_screen_after_a_refused_patch(self):
        session = UiSession("demo")
        show, update = ShowUi(session), UpdateUi(session)
        call = ToolCallContext(room_id="demo", channel_id="agent")
        with tool_turn_context(room_id="demo", actor_id="user", call=call):
            await show.handler(
                "show_ui", {"components": [{"kind": "button", "id": "plan", "label": "Plan"}]}
            )
            screen = {
                "revision": 1,
                "components": [
                    {"kind": "text", "id": "city", "text": "Rome"},
                    {"kind": "button", "id": "visits", "label": "Visits"},
                ],
            }
            with self.assertRaisesRegex(ToolRefusedError, "replace=true"):
                await update.handler("update_ui", screen)
            result = await update.handler("update_ui", screen | {"replace": True})
            self.assertEqual(result, "UI open (revision 2).")
            [msg] = call.structured_content["data"]["messages"]
            nodes = {n["id"]: n for n in msg["updateComponents"]["components"]}
            self.assertEqual(nodes["root"]["children"], ["city", "visits"])
            self.assertNotIn("plan", nodes)
