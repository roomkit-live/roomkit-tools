"""The RoomKit desktop adapters: a capture reaches the model as an image part."""

import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from roomkit.core.exceptions import ToolRefusedError, UnservedToolCallError
from roomkit.providers.ai import AIImagePart, AITextPart
from roomkit_tools import (
    AppOpen,
    AppOpenTool,
    ClipboardPaste,
    ClipboardPasteTool,
    ClipboardRead,
    ClipboardReadTool,
    LocalDesktop,
    ScreenCapture,
    ScreenCaptureTool,
)
from test_desktop import WINDOWS, Fakes


@unittest.skipIf(WINDOWS, "The stand-ins are Unix scripts; Windows is driven through Win32")
class DesktopAdapters(unittest.IsolatedAsyncioTestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.fakes = Fakes(Path(folder.name))
        patcher = patch.dict(os.environ, self.fakes.env())
        patcher.start()
        self.addCleanup(patcher.stop)
        os.environ.pop("WAYLAND_DISPLAY", None)

    async def test_capture_is_text_and_an_image_part(self) -> None:
        capture = ScreenCapture(ScreenCaptureTool(LocalDesktop()))
        self.assertEqual(capture.definition["name"], "screen_capture")
        text, image = await capture.handler("screen_capture", {})
        self.assertIsInstance(text, AITextPart)
        self.assertIn("frontmost window of Notes", text.text)
        self.assertNotIn("iVBOR", text.text)
        self.assertIsInstance(image, AIImagePart)
        self.assertEqual(image.mime_type, "image/png")
        self.assertTrue(image.url.startswith("data:image/png;base64,iVBOR"))
        with self.assertRaises(UnservedToolCallError):
            await capture.handler("clipboard_read", {})

    async def test_clipboard_and_refusals_reach_the_model_as_text(self) -> None:
        desktop = LocalDesktop()
        paste = ClipboardPaste(ClipboardPasteTool(desktop))
        read = ClipboardRead(ClipboardReadTool(desktop))
        self.assertIn(
            "Pasted 6 characters", await paste.handler("clipboard_paste", {"text": "Merci!"})
        )
        self.assertEqual(await read.handler("clipboard_read", {}), "Merci!\n")
        with self.assertRaises(ToolRefusedError):
            await AppOpen(AppOpenTool(desktop)).handler("app_open", {"url": "ftp://example.com"})


if __name__ == "__main__":
    unittest.main()
