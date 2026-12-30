"""Keep the installed adapters usable with a replacement RoomKit core."""

import ast
import importlib
import unittest
from pathlib import Path

import roomkit_tools

# The SDK has no package-level export for these names yet. Keep the list
# narrow so other adapters cannot silently start relying on SDK internals.
_INTERNAL = {
    "roomkit._text.quoted",
    "roomkit.tasks.handback.CALLER_HANDS_BACK",
    "roomkit.tasks.handback.bounded",
    "roomkit.tasks.handback.hand_back",
    "roomkit.tasks.handback.result_text",
    "roomkit.telemetry.redaction.log_content",
    "roomkit.telemetry.redaction.redact",
    "roomkit.video.vision.encode.frame_to_jpeg",
}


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
                    if name in _INTERNAL:
                        continue
                    if not hasattr(module, "__path__") or item.name not in module.__all__:
                        unexpected.add(name)
        self.assertEqual(unexpected, set())
