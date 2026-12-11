import asyncio
import os
import sys
import tempfile
import unittest
from pathlib import Path

from roomkit_tools import (
    DesktopContextSource,
    FolderEventSource,
    InvalidInputError,
    UnsupportedResourceError,
)


class EventSourceTests(unittest.IsolatedAsyncioTestCase):
    async def test_folder_baseline_create_modify_and_stop(self):
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root)
            (directory / "existing").touch()
            source = await FolderEventSource.create(
                directory, wait_for_stable=True, poll_interval_ms=50
            )
            self.addCleanup(source.close)
            (directory / "sub").mkdir()
            (directory / "sub" / "nested").touch()
            if os.name != "nt":
                (directory / "link").symlink_to(directory / "existing")
            file = directory / "new"
            file.write_text("private content")
            self.assertEqual(
                await asyncio.wait_for(anext(source), 3),
                {"kind": "file_created", "name": "new", "size_bytes": 15},
            )
            file.write_bytes(b"")
            self.assertEqual(
                await asyncio.wait_for(anext(source), 3),
                {"kind": "file_modified", "name": "new", "size_bytes": 0},
            )
            pending = asyncio.create_task(anext(source, None))
            await asyncio.sleep(0)
            source.close()
            self.assertIsNone(await asyncio.wait_for(pending, 1))
            self.assertIsNone(await anext(source, None))

    @unittest.skipIf(os.name == "nt", "renaming an open directory is OS dependent")
    async def test_directory_replacement_cannot_redirect_observation(self):
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root) / "selected"
            directory.mkdir()
            source = await FolderEventSource.create(directory, poll_interval_ms=50)
            self.addCleanup(source.close)
            moved = directory.rename(Path(root) / "original")
            directory.mkdir()
            (directory / "unshared").touch()
            (moved / "shared").touch()
            self.assertEqual((await asyncio.wait_for(anext(source), 3))["name"], "shared")

    async def test_desktop_close_never_needs_desktop_access(self):
        if sys.platform != "darwin":
            with self.assertRaises(UnsupportedResourceError):
                DesktopContextSource(["com.apple.Terminal"])
            return
        source = DesktopContextSource(["com.apple.Terminal"])
        source.close()
        self.assertIsNone(await anext(source, None))

    @unittest.skipUnless(sys.platform == "darwin", "macOS context source")
    async def test_browser_keyboard_opt_in_requires_a_domain_and_can_close_before_reading(self):
        factory = DesktopContextSource.with_browser_keyboard_activity
        with self.assertRaisesRegex(InvalidInputError, "approved domain"):
            factory(["com.google.Chrome"], domains=[])
        source = factory(["com.google.Chrome"], domains=["www.google.com"])
        source.close()
        self.assertIsNone(await anext(source, None))
