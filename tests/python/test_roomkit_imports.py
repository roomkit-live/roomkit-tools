"""Keep the installed adapters usable with a replacement RoomKit core."""

import ast
import importlib
import unittest
from pathlib import Path

import roomkit_tools


class RoomKitImports(unittest.TestCase):
    def test_imports_use_the_public_sdk(self):
        root = Path(roomkit_tools.__file__).parent
        unexpected = set()
        for path in root.rglob("*.py"):
            for node in ast.walk(ast.parse(path.read_bytes(), filename=str(path))):
                if not isinstance(node, ast.ImportFrom) or node.level or not node.module:
                    continue
                if node.module.partition(".")[0] != "roomkit":
                    continue
                module = importlib.import_module(node.module)
                for item in node.names:
                    name = f"{node.module}.{item.name}"
                    if not hasattr(module, "__path__") or item.name not in module.__all__:
                        unexpected.add(name)
        self.assertEqual(unexpected, set())
