"""The RoomKit desktop adapters: a capture and a photo reach the model as image parts."""

import os
import tempfile
import unittest
from pathlib import Path
from typing import Any
from unittest.mock import patch

from roomkit.core.exceptions import ToolRefusedError, UnservedToolCallError
from roomkit.providers.ai import AIImagePart, AITextPart
from roomkit_tools import (
    AppOpen,
    AppOpenTool,
    CameraCapture,
    CameraCaptureTool,
    CameraList,
    CameraListTool,
    ClipboardPaste,
    ClipboardPasteTool,
    ClipboardRead,
    ClipboardReadTool,
    DesktopBackend,
    LocalDesktop,
    ScreenCapture,
    ScreenCaptureTool,
)
from test_desktop import WINDOWS, Fakes


class OneCamera(DesktopBackend):
    """A desktop whose one camera always sees the same image."""

    async def list_cameras(self, arguments: dict[str, Any]) -> dict[str, Any]:
        camera = {"name": "FaceTime HD Camera", "id": "built-in", "default": True}
        return {"data": {"cameras": [camera]}, "text": "FaceTime HD Camera (default)\n"}

    async def capture_camera(self, arguments: dict[str, Any]) -> dict[str, Any]:
        data = {
            "camera": "FaceTime HD Camera",
            "original_width": 1,
            "original_height": 1,
            "width": 1,
            "height": 1,
            "resized": False,
            "image": {"mime_type": "image/jpeg", "base64": "/9j/4AAQ"},
        }
        return {"data": data, "text": "Took a photo with FaceTime HD Camera, 1x1 pixels.\n"}


class CameraAdapters(unittest.IsolatedAsyncioTestCase):
    async def test_a_photo_is_text_and_an_image_part(self) -> None:
        photo = CameraCapture(CameraCaptureTool(OneCamera()))
        self.assertEqual(photo.definition["name"], "camera_capture")
        text, image = await photo.handler("camera_capture", {})
        self.assertIsInstance(text, AITextPart)
        self.assertEqual(text.text, "Took a photo with FaceTime HD Camera, 1x1 pixels.\n")
        self.assertIsInstance(image, AIImagePart)
        self.assertEqual(image.mime_type, "image/jpeg")
        self.assertEqual(image.url, "data:image/jpeg;base64,/9j/4AAQ")
        with self.assertRaises(ToolRefusedError):
            await photo.handler("camera_capture", {"camera": ""})
        with self.assertRaises(UnservedToolCallError):
            await photo.handler("screen_capture", {})
        listed = await CameraList(CameraListTool(OneCamera())).handler("camera_list", {})
        self.assertEqual(listed, "FaceTime HD Camera (default)\n")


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
