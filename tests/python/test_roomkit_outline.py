"""Real RoomKit tools locate, read and fix a method using its native outline."""

import asyncio
import importlib.util
import io
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

from example_paths import PYTHON_EXAMPLES
from roomkit.core.exceptions import ToolFailedError, ToolRefusedError, UnservedToolCallError
from roomkit.tools.compose import extract_tools
from roomkit_helpers import served
from roomkit_tools import (
    CodeOutline,
    CodeOutlineTool,
)

EXAMPLE = PYTHON_EXAMPLES / "tools/files/roomkit_outline.py"


class RoomKitOutlineTests(unittest.IsolatedAsyncioTestCase):
    async def test_example_uses_actual_ranges_revisions_and_preserves_other_methods(self):
        spec = importlib.util.spec_from_file_location("outline_example", EXAMPLE)
        example = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(example)
        with tempfile.TemporaryDirectory() as root, redirect_stdout(io.StringIO()) as output:
            events = await example.run(Path(root))
        self.assertEqual(
            [e.name for e in events],
            ["shell", "code_outline", "read", "edit", "diff", "shell", "read"],
        )
        self.assertTrue(all(not e.is_error for e in events))
        # The host's hook reads each call's data as its structured content.
        outline = events[1].structured_content["data"]
        self.assertEqual(outline["total_symbols"], 5)
        self.assertEqual(len(events[2].structured_content["data"]["lines"]), 5)
        self.assertIn("Verified:", output.getvalue())

    async def test_individual_selection_and_error_mapping(self):
        with tempfile.TemporaryDirectory() as root:
            await asyncio.to_thread(Path(root, "source.py").write_text, "def example(): pass\n")
            definitions, handler = extract_tools([CodeOutline(await CodeOutlineTool.create(root))])
            self.assertEqual([d.name for d in definitions], ["code_outline"])
            with self.assertRaises(UnservedToolCallError):
                await handler("shell", {"command": "true"})
            with self.assertRaises(ToolRefusedError):
                await handler("code_outline", {"path": "source.py", "offset": 0})
            _, data = await served(handler, "code_outline", {"path": "source.py"})
            self.assertEqual(data["symbols"][0]["name"], "example")
            _, limited = extract_tools(
                [CodeOutline(await CodeOutlineTool.create(root, max_file_bytes=1))]
            )
            with self.assertRaises(ToolFailedError):
                await limited("code_outline", {"path": "source.py"})
