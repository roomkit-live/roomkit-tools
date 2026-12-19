"""Check native capture and cursor state without starting a desktop session."""

import sys
import unittest
from unittest.mock import patch

from example_paths import PYTHON_EXAMPLES
from roomkit_tools import CursorStatus, NativeScreen, UnsupportedResourceError

EXAMPLES = PYTHON_EXAMPLES / "desktop/native"
with patch.object(sys, "path", [str(EXAMPLES), *sys.path]):
    from native_cursor import NativeCursor


class NativeViews(unittest.IsolatedAsyncioTestCase):
    async def test_closed_native_stream_has_no_frame(self):
        screen = NativeScreen()
        self.assertEqual(screen.sequence(), 0)
        with self.assertRaises(UnsupportedResourceError):
            await screen.fresh_frame(0)
        await screen.close()
        with self.assertRaises(UnsupportedResourceError):
            screen.frame()

    async def test_feedback_uses_the_native_overlay(self):
        cursor = NativeCursor(visible=False)
        cursor.update(CursorStatus.Transcribing, "RBC", final=False)
        self.assertEqual((cursor.state, cursor.caption), ("transcribing", ("RBC", False)))
