"""The wheel runs the native session without RoomKit or a display."""

import unittest

from roomkit_tools import InvalidInputError, UiSession


class UiTests(unittest.IsolatedAsyncioTestCase):
    async def test_missing_control_label_names_the_control_and_keeps_the_revision(self):
        session = UiSession("trip")
        picker = {"id": "season", "kind": "choice_picker", "options": ["Summer", "Winter"]}
        for kind in ("text_field", "check_box", "button", "choice_picker"):
            node = picker if kind == "choice_picker" else {"id": "season", "kind": kind}
            with self.assertRaisesRegex(InvalidInputError, "season.*label"):
                await session.call("show_ui", {"components": [node]})
        with self.assertRaisesRegex(InvalidInputError, "season.*138 UTF-8 bytes.*128"):
            await session.call("show_ui", {"components": [picker | {"label": "é" * 69}]})
        question = {"id": "step", "kind": "text", "text": "## Which season?"}
        result = await session.call("show_ui", {"components": [question, picker]})
        self.assertEqual(result["data"]["revision"], 1)
        nodes = result["data"]["messages"][0]["createSurface"]["components"]
        choice = next(n for n in nodes if n["id"] == "season")
        self.assertEqual(choice["label"], "Which season?")

    async def test_local_photo(self):
        session = UiSession("photos")
        image = {"kind": "image", "id": "cover", "asset": "city", "description": "Rome"}
        with self.assertRaises(InvalidInputError):
            await session.call("show_ui", {"components": [image | {"asset": "../city"}]})
        view = await session.call("show_ui", {"components": [image]})
        nodes = view["data"]["messages"][0]["createSurface"]["components"]
        photo = next(n for n in nodes if n["component"] == "Image")
        self.assertEqual(photo["url"], "asset://roomkit/city")
        self.assertEqual(photo["description"], "Rome")

    async def test_tabs_and_multiple_choices(self):
        session = UiSession("demo")
        view = await session.call(
            "show_ui",
            {
                "components": [
                    {
                        "kind": "tabs",
                        "id": "plan",
                        "tabs": [
                            {"title": "Overview", "child": "summary"},
                            {"title": "Options", "child": "topics"},
                        ],
                    },
                    {
                        "kind": "metrics",
                        "id": "summary",
                        "items": [{"label": "Group", "value": "4", "icon": "person"}],
                    },
                    {
                        "kind": "choice_picker",
                        "id": "topics",
                        "label": "Topics",
                        "multiple": True,
                        "options": ["Art", "Music"],
                    },
                    {"kind": "button", "id": "go", "label": "Plan", "fields": ["topics"]},
                ]
            },
        )
        surface = view["data"]["messages"][0]["createSurface"]
        nodes = {n["id"]: n for n in surface["components"]}
        self.assertEqual(nodes["root"]["children"], ["plan", "go"])
        self.assertEqual(nodes["topics"]["variant"], "multipleSelection")
        self.assertEqual(surface["dataModel"], {"topics": []})
        values = {"topics": ["Art", "Music"]}
        reply = await session.accept_action(
            {
                "version": "1.0",
                "action": {
                    "surfaceId": "demo",
                    "name": "go",
                    "sourceComponentId": "go",
                    "timestamp": "2026-01-01T10:00:00Z",
                    "context": {"revision": 1, **values},
                },
            }
        )
        self.assertEqual(reply["fields"], values)

    async def test_user_reply_and_patch(self):
        session = UiSession("first")
        show = {
            "components": [
                {"kind": "row", "id": "root", "children": ["city", "choose"]},
                {"kind": "text_field", "id": "city", "label": "City"},
                {"kind": "button", "id": "choose", "label": "OK", "fields": ["city"]},
            ]
        }
        output = await session.call("show_ui", show)
        [msg] = output["data"]["messages"]
        self.assertEqual(msg["version"], "1.0")
        self.assertEqual(msg["createSurface"]["dataModel"], {"city": ""})
        self.assertNotIn("createSurface", output["text"])
        action = {
            "version": "1.0",
            "action": {
                "surfaceId": "first",
                "name": "choose",
                "sourceComponentId": "choose",
                "timestamp": "2026-01-01T10:00:00Z",
                "context": {"revision": 1, "city": "Québec"},
            },
        }
        other = UiSession("second")
        await other.call("show_ui", show)
        with self.assertRaises(InvalidInputError):
            await other.accept_action(action)
        self.assertEqual(
            await session.accept_action(action),
            {"button": "choose", "revision": 1, "fields": {"city": "Québec"}},
        )
        patch = {"revision": 1, "components": [{"kind": "text", "id": "root", "text": "Done"}]}
        edited = await session.call("update_ui", patch)
        messages = edited["data"]["messages"]
        self.assertEqual(messages[0]["updateDataModel"]["path"], "/city")
        self.assertIsNone(messages[0]["updateDataModel"]["value"])
        self.assertEqual(messages[1]["updateComponents"]["surfaceId"], "first")
        with self.assertRaisesRegex(
            InvalidInputError, r"Stale UI revision 1\. Current revision is 2"
        ):
            await session.call("update_ui", patch)
        with self.assertRaises(InvalidInputError):
            await session.accept_action(action)
        closed = await session.call("dismiss_ui", {"revision": 2})
        self.assertEqual(closed["data"]["messages"][0]["deleteSurface"]["surfaceId"], "first")

    async def test_model_cannot_choose_session_catalog_or_code(self):
        session = UiSession("one")
        label = {"kind": "text", "id": "root", "text": "OK"}
        for args in [
            {"components": [label], "surfaceId": "other"},
            {"components": [label], "catalogId": "untrusted"},
            {"components": [label | {"onClick": "run()"}]},
            {"components": [label | {"kind": "html"}]},
            {"components": [label | {"id": "__proto__"}]},
        ]:
            with self.assertRaises(InvalidInputError):
                await session.call("show_ui", args)
        with self.assertRaises(InvalidInputError):
            await session.call("accept_action", {})
        await session.call("show_ui", {"components": [label]})
