"""Exercise native validation with independent and injected recipe stores."""

import json
import unittest

from roomkit_tools import InvalidInputError, ManageRecipe, RecipeTool
from roomkit_tools.recipe import MemoryRecipeBackend


def tea() -> dict:
    return {
        "action": "create",
        "title": "Tea",
        "servings": 2,
        "ingredients": ["2 tea bags", "500 ml water"],
        "steps": ["Heat water.", "Add tea.", "Steep."],
    }


class RecipeTests(unittest.IsolatedAsyncioTestCase):
    async def test_navigation_and_scope(self) -> None:
        backend = MemoryRecipeBackend()
        tool = await RecipeTool.create(backend=backend)
        definition = ManageRecipe(tool).definition
        self.assertEqual(definition["name"], "manage_recipe")
        self.assertTrue(definition["changes_state"])
        result = await tool.call(tea())
        self.assertEqual(json.loads(result["text"]), result["data"])
        result["data"]["steps"].clear()
        self.assertEqual(len(backend.load()["steps"]), 3)
        for action, step, viewing in [
            ("previous", 1, False),
            ("next", 2, False),
            ("ingredients", 2, True),
            ("show", 2, True),
            ("resume", 2, False),
            ("next", 3, False),
            ("next", 3, False),
        ]:
            data = (await tool.manage_recipe(action))["data"]
            self.assertEqual((data["step"], data["showing_ingredients"]), (step, viewing))
        result = await tool.manage_recipe("go_to", step=1)
        self.assertEqual(result["data"]["step"], 1)
        with self.assertRaises(InvalidInputError):
            await RecipeTool(backend=MemoryRecipeBackend()).manage_recipe("status")

    async def test_invalid_edits_do_not_erase_data(self) -> None:
        backend = MemoryRecipeBackend()
        tool = RecipeTool(backend=backend)
        saved = (await tool.call(tea()))["data"]
        for args in [
            dict(tea(), title=" "),
            dict(tea(), servings=0),
            dict(tea(), steps=["x" * 241]),
            dict(tea(), ingredients=["tea"] * 25),
            dict(tea(), action="next"),
            {"action": "go_to", "step": 4},
            {"action": "status", "backend": "elsewhere"},
        ]:
            with self.assertRaises(InvalidInputError):
                await tool.call(args)
            self.assertEqual(backend.load(), saved)

    async def test_host_edits_are_visible_and_reads_never_write(self) -> None:
        class Host:
            writes = 0
            value = None

            def load(self):
                return self.value

            def save(self, value):
                self.writes += 1
                self.value = value

        store = Host()
        tool = RecipeTool(backend=store)
        await tool.call(tea())
        store.value["step"] = 2
        for action in ("show", "status"):
            self.assertEqual((await tool.manage_recipe(action))["data"]["step"], 2)
        self.assertEqual(store.writes, 1)
        self.assertEqual((await tool.manage_recipe("next"))["data"]["step"], 3)


if __name__ == "__main__":
    unittest.main()
