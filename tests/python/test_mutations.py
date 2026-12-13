"""Installed mutation bindings, shared scopes and the Rust commit contract."""

from __future__ import annotations

import asyncio
import hashlib
import importlib.util
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from roomkit_tools import (
    AccessRefusedError,
    Copy,
    CopyTool,
    Edit,
    EditTool,
    InvalidInputError,
    LimitExceededError,
    MakeDirectory,
    MakeDirectoryTool,
    Move,
    MoveTool,
    MutationPreview,
    ReadTool,
    ToolIOError,
    Trash,
    TrashTool,
    UnsupportedResourceError,
    Workspace,
    Write,
    WriteTool,
    _native,
)
from text_helpers import content


def revision(content: bytes) -> str:
    return "sha256:" + hashlib.sha256(content).hexdigest()


class MutationTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.workspace = Workspace(self.root)
        self.write = await WriteTool.create(self.workspace)
        self.edit = await EditTool.create(self.workspace)
        self.read = await ReadTool.create(self.workspace)

    async def test_import_configuration_and_schemas_do_not_require_roomkit(self) -> None:
        self.assertIsNone(importlib.util.find_spec("roomkit"))
        workspace = Workspace(self.root / "later")
        self.assertEqual(os.fspath(workspace), str(self.root / "later"))
        self.assertFalse(await asyncio.to_thread(Path(workspace).exists))
        for facade, standalone, native, name in [
            (Write, WriteTool, _native._WriteTool, "write"),
            (Edit, EditTool, _native._EditTool, "edit"),
        ]:
            definition = standalone.definition()
            self.assertEqual(definition, json.loads(native.definition_json()))
            self.assertEqual(definition["name"], name)
            self.assertFalse(definition["input_schema"]["additionalProperties"])
            self.assertIn("expected_revision", definition["input_schema"]["properties"])
            self.assertIn("revision", definition["output_schema"]["properties"])
            adapter = facade(await standalone.create(self.root))
            self.assertEqual(adapter.definition["parameters"], definition["input_schema"])
            definition["name"] = "changed"
            self.assertEqual(standalone.definition()["name"], name)
        with self.assertRaises(InvalidInputError):
            Workspace("")

    async def test_scoped_workspace_applies_to_read_and_mutation_tools(self) -> None:
        with tempfile.TemporaryDirectory() as extra:
            root = str(await asyncio.to_thread(Path(extra).resolve))
            private = self.root.resolve() / "private"
            private.mkdir()
            scoped = self.workspace.scoped([(root, extra)], [str(private)])
            write = await WriteTool.create(scoped)
            reader = await ReadTool.create(scoped)
            target = Path(extra) / "result"
            await write.write(target, "saved")
            self.assertEqual((await reader.read(target))["data"]["path"], str(target.resolve()))
            with self.assertRaises(AccessRefusedError):
                await self.read.read(target)
            with self.assertRaises(AccessRefusedError):
                await write.write(private / "new", "denied")
            self.assertFalse((private / "new").exists())

    async def test_write_preview_checks_the_target_without_creating_parents(self) -> None:
        path = Path("new/file.txt")
        proposed = await self.write.preview(path, "new\n")
        self.assertIsInstance(proposed, MutationPreview)
        self.assertIsNone(proposed.expected_revision)
        self.assertIn("+new", proposed.text)
        self.assertFalse(proposed.clipped)
        self.assertFalse((self.root / "new").exists())

        await self.write.write(path, "first")
        with self.assertRaises(AccessRefusedError):
            await self.write.preview(path, "new")
        unchanged = await self.write.preview(path, "first", overwrite=True)
        self.assertEqual(unchanged, MutationPreview(revision(b"first"), "", False))
        changed = await self.write.preview(path, "second", overwrite=True)
        self.assertIn("-first", changed.text)
        self.assertIn("+second", changed.text)
        self.assertEqual(changed.expected_revision, revision(b"first"))
        self.assertEqual((self.root / path).read_bytes(), b"first")
        with self.assertRaises(AccessRefusedError):
            await self.write.preview(
                path, "new", overwrite=True, expected_revision=revision(b"old")
            )

    async def test_edit_preview_uses_the_file_endings_and_protects_against_stale_edits(
        self,
    ) -> None:
        original = b"a\r\nb\r\na\r\nb\r\n"
        path = self.root / "note"
        path.write_bytes(original)
        with self.assertRaises(InvalidInputError):
            await self.edit.preview(path, "a\nb", "other")
        proposed = await self.edit.preview(path, "a\nb", "other", replace_all=True)
        self.assertEqual(proposed.expected_revision, revision(original))
        self.assertFalse(proposed.clipped)
        self.assertEqual(proposed.text.count("+other"), 2)
        self.assertEqual(path.read_bytes(), original)
        path.write_bytes(original + b"extra\r\n")
        for operation in (self.edit.preview, self.edit.edit):
            with self.assertRaises(AccessRefusedError):
                await operation(
                    path,
                    "a\nb",
                    "other",
                    replace_all=True,
                    expected_revision=proposed.expected_revision,
                )
        self.assertEqual(path.read_bytes(), original + b"extra\r\n")

    async def test_clipped_preview_retains_revision_and_respects_file_limits(self) -> None:
        original = b"line\n" * 20_000 + b"end"
        path = self.root / "long"
        path.write_bytes(original)
        proposed = await self.edit.preview(path, "end", "done")
        self.assertTrue(proposed.clipped)
        self.assertIn("comparison limit", proposed.text)
        self.assertEqual(proposed.expected_revision, revision(original))
        small = await EditTool.create(self.workspace, max_file_bytes=10)
        with self.assertRaises(LimitExceededError):
            await small.preview(path, "end", "done")
        self.assertEqual(path.read_bytes(), original)

    async def test_create_edit_remove_and_read_with_revisions(self) -> None:
        first = "Order 43 - Alex: 2 items at 10:00\n"
        second = "Order 44 - Sam: 1 item at 11:00\n"
        written = await self.write.write(Path("orders.txt"), first)
        self.assertEqual(
            written["data"],
            {
                "path": "orders.txt",
                "created": True,
                "changed": True,
                "bytes_written": len(first.encode()),
                "revision": revision(first.encode()),
                "created_directories": [],
            },
        )
        added = await self.edit.edit(
            "orders.txt", first, first + second, expected_revision=written["data"]["revision"]
        )
        changed = await self.edit.edit(
            "orders.txt", "2 items", "3 items", expected_revision=added["data"]["revision"]
        )
        removed = await self.edit.edit(
            "orders.txt", second, "", expected_revision=changed["data"]["revision"]
        )
        result = await self.read.read("orders.txt")
        self.assertEqual(content(result["text"]), "1: Order 43 - Alex: 3 items at 10:00\n")
        self.assertEqual(result["data"]["revision"], removed["data"]["revision"])
        self.assertEqual(removed["data"]["replacements"], 1)
        self.assertTrue((self.root / "orders.txt").is_file())

    async def test_overwrite_requires_explicit_flag_even_with_a_revision(self) -> None:
        result = await self.write.write("file.txt", "first")
        rev = result["data"]["revision"]
        for options in [{}, {"expected_revision": rev}]:
            with self.assertRaises(AccessRefusedError):
                await self.write.write("file.txt", "second", **options)
            self.assertEqual((self.root / "file.txt").read_text(), "first")
        overwritten = await self.write.write(
            "file.txt", "second", overwrite=True, expected_revision=rev
        )
        self.assertFalse(overwritten["data"]["created"])
        self.assertTrue(overwritten["data"]["changed"])
        self.assertEqual(overwritten["data"]["revision"], revision(b"second"))

    async def test_stale_revisions_refuse_mutations_even_when_text_still_matches(self) -> None:
        await self.write.write("file.txt", "token: A\nother: X\n")
        old = (await self.read.read("file.txt"))["data"]["revision"]
        current = b"token: A\nother: Y\n"
        (self.root / "file.txt").write_bytes(current)
        for operation in [
            self.write.write("file.txt", "replacement", overwrite=True, expected_revision=old),
            self.edit.edit("file.txt", "A", "B", expected_revision=old),
        ]:
            with self.assertRaises(AccessRefusedError):
                await operation
            self.assertEqual((self.root / "file.txt").read_bytes(), current)
        with self.assertRaises(AccessRefusedError):
            await self.write.write("missing.txt", "value", expected_revision=old)
        self.assertFalse((self.root / "missing.txt").exists())
        with self.assertRaises(InvalidInputError):
            await self.edit.edit("file.txt", "A", "B", expected_revision="not-a-revision")

    async def test_exact_matching_ambiguity_and_empty_replacement(self) -> None:
        await self.write.write("file.txt", "same same\n")
        for old in ["", "absent", "same", "Same"]:
            with self.assertRaises(InvalidInputError):
                await self.edit.edit("file.txt", old, "new")
        self.assertEqual((self.root / "file.txt").read_bytes(), b"same same\n")
        result = await self.edit.edit("file.txt", "same", "", replace_all=True)
        self.assertEqual(result["data"]["replacements"], 2)
        self.assertEqual((self.root / "file.txt").read_bytes(), b" \n")
        with self.assertRaises(InvalidInputError):
            await self.edit.edit("file.txt", "absent", "new", replace_all=True)

    async def test_raw_bytes_revision_and_no_op_are_preserved(self) -> None:
        text = "\ufefffirst π\r\nsecond\r\n"
        written = await self.write.write("file.txt", text)
        raw = text.encode()
        self.assertEqual((self.root / "file.txt").read_bytes(), raw)
        self.assertEqual(written["data"]["revision"], revision(raw))
        read = await self.read.read("file.txt")
        self.assertEqual(read["data"]["revision"], revision(raw))
        edited = await self.edit.edit("file.txt", "second", "last", expected_revision=revision(raw))
        expected = "\ufefffirst π\r\nlast\r\n".encode()
        self.assertEqual((self.root / "file.txt").read_bytes(), expected)
        self.assertEqual(edited["data"]["bytes_before"], len(raw))
        self.assertEqual(edited["data"]["bytes_after"], len(expected))
        before = (self.root / "file.txt").stat()
        for result in [
            await self.write.write("file.txt", expected.decode(), overwrite=True),
            await self.edit.edit("file.txt", "last", "last"),
        ]:
            self.assertFalse(result["data"]["changed"])
            self.assertEqual(result["data"]["revision"], revision(expected))
        after = (self.root / "file.txt").stat()
        self.assertEqual((before.st_ino, before.st_mtime_ns), (after.st_ino, after.st_mtime_ns))
        emptied = await self.write.write("file.txt", "", overwrite=True)
        self.assertEqual(emptied["data"]["bytes_written"], 0)
        self.assertEqual((self.root / "file.txt").read_bytes(), b"")

    async def test_input_limits_and_binary_files_fail_without_side_effects(self) -> None:
        for cls in [WriteTool, EditTool]:
            for value in [0, -1, True, "4", 2**64]:
                with (
                    self.subTest(tool=cls.__name__, bound=value),
                    self.assertRaises(InvalidInputError),
                ):
                    await cls.create(self.workspace, max_file_bytes=value)
        write = await WriteTool.create(self.workspace, max_file_bytes=4)
        edit = await EditTool.create(self.workspace, max_file_bytes=4)
        with self.assertRaises(LimitExceededError):
            await write.write("new.txt", "πππ")
        self.assertFalse((self.root / "new.txt").exists())
        await write.write("file.txt", "aaaa")
        with self.assertRaises(LimitExceededError):
            await edit.edit("file.txt", "a", "bb", replace_all=True)
        self.assertEqual((self.root / "file.txt").read_bytes(), b"aaaa")
        (self.root / "file.txt").write_bytes(b"oversized")
        with self.assertRaises(LimitExceededError):
            await write.write("file.txt", "ok", overwrite=True)
        with self.assertRaises(LimitExceededError):
            await edit.edit("file.txt", "o", "a")
        for raw in [b"bad\0", b"\xff"]:
            (self.root / "file.txt").write_bytes(raw)
            with self.assertRaises(UnsupportedResourceError):
                await self.write.write("file.txt", "new", overwrite=True)
            self.assertEqual((self.root / "file.txt").read_bytes(), raw)
            with self.assertRaises(UnsupportedResourceError):
                await self.edit.edit("file.txt", "bad", "good")
        with self.assertRaises(UnsupportedResourceError):
            await self.write.write("new.txt", "bad\0")

    async def test_rust_input_types_reject_invalid_shapes(self) -> None:
        for tool, base, invalid_values in [
            (
                self.write,
                {"path": "file.txt", "content": "value"},
                [{"content": 1}, {"overwrite": "yes"}],
            ),
            (
                self.edit,
                {"path": "file.txt", "old_text": "x", "new_text": "y"},
                [{"old_text": False}, {"replace_all": 1}],
            ),
        ]:
            for invalid in invalid_values + [
                {"path": 3},
                {"expected_revision": 1},
                {"unknown": True},
            ]:
                with self.assertRaises(InvalidInputError):
                    await tool.call({**base, **invalid})
            with self.assertRaises(InvalidInputError):
                await tool.call({})
        self.assertFalse((self.root / "file.txt").exists())

    async def test_paths_parent_requirements_and_leaf_symlinks(self) -> None:
        child = self.root / "child"
        child.mkdir()
        workspace = Workspace(child)
        write = await WriteTool.create(workspace)
        edit = await EditTool.create(workspace)
        (self.root / "outside.txt").write_text("outside")
        for path in ["../outside.txt", str(self.root / "outside.txt")]:
            with self.assertRaises(AccessRefusedError):
                await write.write(path, "changed", overwrite=True)
            with self.assertRaises(AccessRefusedError):
                await edit.edit(path, "outside", "changed")
        created = await write.write("absent/nested/file.txt", "value")
        self.assertEqual(created["data"]["created_directories"], ["absent", "absent/nested"])
        self.assertEqual((child / "absent/nested/file.txt").read_text(), "value")
        with self.assertRaises(InvalidInputError) as caught:
            await edit.edit("missing-file", "a", "b")
        self.assertEqual(
            str(caught.exception), "Invalid input: no such file or directory: missing-file"
        )
        if os.name == "posix":
            await write.write("file.txt", "value")
            (child / "link.txt").symlink_to(child / "file.txt")
            with self.assertRaises(AccessRefusedError):
                await write.write("link.txt", "new", overwrite=True)
            with self.assertRaises(AccessRefusedError):
                await edit.edit("link.txt", "value", "new")
            self.assertEqual((child / "file.txt").read_text(), "value")

    async def test_concurrent_write_and_edit_share_revision_check_and_commit(self) -> None:
        workspace = Workspace(self.root)
        write, edit = await asyncio.gather(WriteTool.create(workspace), EditTool.create(workspace))
        old = (await write.write("file.txt", "original\n"))["data"]["revision"]
        results = await asyncio.gather(
            write.write("file.txt", "written\n", overwrite=True, expected_revision=old),
            edit.edit("file.txt", "original", "edited", expected_revision=old),
            return_exceptions=True,
        )
        self.assertEqual(sum(isinstance(result, dict) for result in results), 1)
        self.assertEqual(sum(isinstance(result, AccessRefusedError) for result in results), 1)
        self.assertIn((self.root / "file.txt").read_text(), {"written\n", "edited\n"})

    async def test_concurrent_edits_do_not_lose_unrelated_updates(self) -> None:
        workspace = Workspace(self.root)
        edits = await asyncio.gather(*(EditTool.create(workspace) for _ in range(8)))
        (self.root / "file.txt").write_text("".join(f"slot{i}=old\n" for i in range(8)))
        await asyncio.gather(
            *(tool.edit("file.txt", f"slot{i}=old", f"slot{i}=new") for i, tool in enumerate(edits))
        )
        self.assertEqual(
            (self.root / "file.txt").read_text(), "".join(f"slot{i}=new\n" for i in range(8))
        )

    async def test_native_precancellation_has_no_effect_and_allows_retry(self) -> None:
        cancelled = _native._Cancellation()
        cancelled.cancel()
        for native, arguments in [
            (_native._WriteTool, {"path": "file.txt", "content": "value"}),
            (_native._EditTool, {"path": "file.txt", "old_text": "old", "new_text": "new"}),
        ]:
            with self.assertRaises(asyncio.CancelledError):
                await native.create(self.workspace._native, "{}", cancelled)
            tool = await native.create(self.workspace._native, "{}", _native._Cancellation())
            with self.assertRaises(asyncio.CancelledError):
                await tool.preview(json.dumps(arguments), cancelled)
            with self.assertRaises(asyncio.CancelledError):
                await tool.call(json.dumps(arguments), cancelled)
        self.assertFalse((self.root / "file.txt").exists())
        await self.write.write("file.txt", "retry")
        self.assertEqual((self.root / "file.txt").read_text(), "retry")

    async def test_python_cancellation_preserves_whole_file_and_settles_worker(self) -> None:
        before = b"old\n" + b"line\n" * (4 * 1024 * 1024)
        write = await WriteTool.create(self.workspace, max_file_bytes=32 * 1024 * 1024)
        edit = await EditTool.create(self.workspace, max_file_bytes=32 * 1024 * 1024)
        for tool, arguments, after in [
            (write, {"path": "large.txt", "content": "new\n", "overwrite": True}, b"new\n"),
            (
                edit,
                {"path": "large.txt", "old_text": "old", "new_text": "new"},
                b"new" + before[3:],
            ),
        ]:
            (self.root / "large.txt").write_bytes(before)
            cancel = _native._Cancellation()
            with patch("roomkit_tools.fs._native._Cancellation", return_value=cancel):
                task = asyncio.create_task(tool.call(arguments))
                await asyncio.sleep(0)
                self.assertFalse(task.done())
                task.cancel()
                with self.assertRaises(asyncio.CancelledError):
                    await task
            self.assertTrue(cancel.is_cancelled())
            # A subsequent operation on the same scope waits for any worker
            # whose commit had already started. Never assume cancellation rolls back.
            await write.write("barrier.txt", "done", overwrite=True)
            self.assertIn((self.root / "large.txt").read_bytes(), [before, after])
            self.assertEqual(list(self.root.glob(".roomkit-write-*")), [])

    async def test_mutation_io_does_not_block_the_python_event_loop(self) -> None:
        (self.root / "large.txt").write_bytes(b"old\n" + b"line\n" * (6 * 1024 * 1024))
        edit = await EditTool.create(self.workspace, max_file_bytes=32 * 1024 * 1024)
        task = asyncio.create_task(edit.edit("large.txt", "old", "new"))
        ticks = 0
        async with asyncio.timeout(15):
            while not task.done():
                await asyncio.sleep(0.001)
                ticks += 1
        self.assertGreater(ticks, 1)
        self.assertTrue((await task)["data"]["changed"])


class EntryTests(unittest.IsolatedAsyncioTestCase):
    """Move, copy and make a directory through the installed bindings. The
    trash tool is called only where it must refuse: no test here puts
    anything in the system's trash."""

    async def asyncSetUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = await asyncio.to_thread(Path(directory.name).resolve)
        (self.root / "Downloads").mkdir()
        (self.root / "Downloads/report.pdf").write_bytes(b"%PDF-1.7 report")
        self.workspace = Workspace(self.root)
        self.move = await MoveTool.create(self.workspace)
        self.copy = await CopyTool.create(self.workspace)
        self.make = await MakeDirectoryTool.create(self.workspace)
        self.trash = await TrashTool.create(self.workspace)

    async def test_definitions_promise_nothing_is_overwritten(self) -> None:
        for facade, standalone, native, name, fields in [
            (Move, MoveTool, _native._MoveTool, "move", {"source", "destination"}),
            (Copy, CopyTool, _native._CopyTool, "copy", {"source", "destination"}),
            (
                MakeDirectory,
                MakeDirectoryTool,
                _native._MakeDirectoryTool,
                "make_directory",
                {"path"},
            ),
            (Trash, TrashTool, _native._TrashTool, "trash", {"path"}),
        ]:
            definition = standalone.definition()
            self.assertEqual(definition, json.loads(native.definition_json()))
            self.assertEqual(definition["name"], name)
            self.assertIn("othing is overwritten", definition["description"])
            self.assertIn("the person asked for or agreed to", definition["description"])
            schema = definition["input_schema"]
            self.assertFalse(schema["additionalProperties"])
            self.assertEqual(set(schema["properties"]), fields)
            self.assertEqual(set(schema["required"]), fields)
            adapter = facade(await standalone.create(self.workspace))
            self.assertEqual(adapter.definition["parameters"], schema)
            self.assertIs(adapter.definition["changes_state"], True)

    async def test_a_download_is_filed_copied_and_never_overwrites(self) -> None:
        made = await self.make.make_directory(Path("Documents/pdf"))
        self.assertEqual(
            made["data"],
            {
                "path": "Documents/pdf",
                "created": True,
                "created_directories": ["Documents", "Documents/pdf"],
            },
        )
        again = await self.make.make_directory("Documents/pdf/")
        self.assertFalse(again["data"]["created"])
        moved = await self.move.move(Path("Downloads/report.pdf"), "Documents/pdf/report.pdf")
        self.assertEqual(
            moved["data"],
            {
                "source": "Downloads/report.pdf",
                "destination": "Documents/pdf/report.pdf",
                "kind": "file",
                "created_directories": [],
            },
        )
        self.assertEqual(
            moved["text"],
            'move "Downloads/report.pdf" to "Documents/pdf/report.pdf": file\n',
        )
        copied = await self.copy.copy("Documents", self.root / "Backup" / "Documents")
        self.assertEqual(
            copied["data"],
            {
                "source": "Documents",
                "destination": "Backup/Documents",
                "kind": "directory",
                "files": 1,
                "directories": 2,
                "bytes": 15,
                "created_directories": ["Backup"],
            },
        )
        for call in (
            self.move.move("Backup/Documents", "Documents"),
            self.copy.copy("Documents/pdf/report.pdf", "Backup/Documents/pdf/report.pdf"),
            self.make.make_directory("Documents/pdf/report.pdf"),
        ):
            with self.assertRaises(AccessRefusedError):
                await call
        for call in (
            self.move.move("Documents", "Documents/pdf/inner"),
            self.copy.copy("Downloads/report.pdf", "elsewhere.pdf"),
            self.move.move("Documents/pdf/report.pdf", "Documents/"),
        ):
            with self.assertRaises(InvalidInputError):
                await call
        self.assertEqual((self.root / "Documents/pdf/report.pdf").read_bytes(), b"%PDF-1.7 report")
        self.assertEqual(
            (self.root / "Backup/Documents/pdf/report.pdf").read_bytes(), b"%PDF-1.7 report"
        )
        self.assertEqual(
            sorted(p.name for p in self.root.iterdir()), ["Backup", "Documents", "Downloads"]
        )

    async def test_roots_outside_paths_and_scoped_bounds_are_refused(self) -> None:
        with tempfile.TemporaryDirectory() as extra:
            extra_root = await asyncio.to_thread(Path(extra).resolve)
            private = self.root / "private"
            private.mkdir()
            (private / "key").write_text("secret")
            scoped = self.workspace.scoped([(str(extra_root), extra)], [str(private)])
            move = await MoveTool.create(scoped)
            copy = await CopyTool.create(scoped)
            make = await MakeDirectoryTool.create(scoped)
            trash = await TrashTool.create(scoped)
            moved = await move.move("Downloads/report.pdf", extra_root / "report.pdf")
            self.assertEqual(moved["data"]["destination"], str(extra_root / "report.pdf"))
            for source in (".", extra, "private", "private/key", "../outside"):
                for call in (move.move(source, "x"), copy.copy(source, "x")):
                    with self.assertRaises(AccessRefusedError):
                        await call
            for path in (".", extra, "private", "private/key", "../outside.pdf"):
                with self.assertRaises(AccessRefusedError):
                    await trash.trash(path)
            with self.assertRaises(InvalidInputError):
                await trash.trash("Downloads/missing.pdf")
            for path in ("private/new", "../outside"):
                with self.assertRaises(AccessRefusedError):
                    await make.make_directory(path)
            self.assertEqual((private / "key").read_text(), "secret")
            self.assertFalse((self.root.parent / "outside").exists())

    async def test_copy_source_scope_never_expands_destination_permissions(self) -> None:
        downloads = self.root / "Downloads"
        source = downloads / "report.pdf"
        private = downloads / "private"
        private.mkdir()
        (private / "key").write_bytes(b"secret")
        documents = self.root / "Documents"
        documents.mkdir()
        writable = Workspace(documents)
        readable = writable.scoped([(str(downloads), str(downloads))], [str(private)])
        default = await CopyTool.create(writable)
        with self.assertRaises(AccessRefusedError):
            await default.copy(source, "report.pdf")
        with self.assertRaises(InvalidInputError):
            await default.call(
                {
                    "source": str(source),
                    "destination": "report.pdf",
                    "source_workspace": str(downloads),
                }
            )
        copy = await CopyTool.create(writable, source_workspace=readable)
        await copy.copy(source, "report.pdf")
        self.assertEqual((documents / "report.pdf").read_bytes(), source.read_bytes())
        with self.assertRaises(AccessRefusedError):
            await copy.copy("report.pdf", downloads / "export.pdf")
        with self.assertRaises(AccessRefusedError):
            await copy.copy(private / "key", "key")
        self.assertFalse((downloads / "export.pdf").exists())
        self.assertFalse((documents / "key").exists())

    async def test_copy_uses_the_source_root_for_relative_input_and_keeps_limits(self) -> None:
        source = Workspace(self.root / "Downloads")
        small = await CopyTool.create(self.workspace, source_workspace=source, max_total_bytes=1)
        with self.assertRaises(LimitExceededError):
            await small.copy("report.pdf", "small.pdf")
        self.assertFalse((self.root / "small.pdf").exists())
        copy = await CopyTool.create(self.workspace, source_workspace=source)
        await copy.copy("report.pdf", "saved.pdf")
        self.assertEqual((self.root / "saved.pdf").read_bytes(), b"%PDF-1.7 report")

    async def test_limits_validation_and_a_copy_past_its_bound(self) -> None:
        album = self.root / "album"
        (album / "2026").mkdir(parents=True)
        (album / "2026/beach.jpg").write_bytes(b"0123456789")
        for keywords in ({"max_entries": 0}, {"max_total_bytes": 0}):
            for tool in (MoveTool, CopyTool):
                with self.assertRaises(InvalidInputError):
                    await tool.create(self.workspace, **keywords)
        small = await CopyTool.create(self.workspace, max_entries=2)
        with self.assertRaisesRegex(LimitExceededError, r"max_entries \(2\)"):
            await small.copy("album", "copy")
        tight = await CopyTool.create(self.workspace, max_total_bytes=9)
        with self.assertRaisesRegex(LimitExceededError, r"max_total_bytes \(9\)"):
            await tight.copy("album", "copy")
        self.assertFalse((self.root / "copy").exists())
        self.assertEqual(sorted(p.name for p in self.root.iterdir()), ["Downloads", "album"])

    async def test_native_precancellation_changes_nothing(self) -> None:
        token = _native._Cancellation()
        token.cancel()
        with patch.object(_native, "_Cancellation", return_value=token):
            for call in (
                self.move.move("Downloads/report.pdf", "Documents/report.pdf"),
                self.copy.copy("Downloads/report.pdf", "Documents/report.pdf"),
                self.make.make_directory("Documents"),
                self.trash.trash("Downloads/report.pdf"),
            ):
                with self.assertRaises(asyncio.CancelledError):
                    await call
        self.assertEqual(sorted(p.name for p in self.root.iterdir()), ["Downloads"])
        self.assertTrue((self.root / "Downloads/report.pdf").is_file())


class WorkspaceLifecycleTests(unittest.TestCase):
    def test_relative_root_retry_and_reuse_across_event_loops(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            cwd = Path.cwd()
            try:
                os.chdir(directory)
                workspace = Workspace("later")
            finally:
                os.chdir(cwd)
            self.assertEqual(os.fspath(workspace), str(Path(directory) / "later"))
            with self.assertRaises(ToolIOError):
                asyncio.run(WriteTool.create(workspace))
            Path(workspace).mkdir()
            write = asyncio.run(WriteTool.create(workspace))
            edit = asyncio.run(EditTool.create(workspace))
            first = asyncio.run(write.write("file.txt", "old"))
            result = asyncio.run(
                edit.edit("file.txt", "old", "new", expected_revision=first["data"]["revision"])
            )
            self.assertEqual(result["data"]["revision"], revision(b"new"))
            self.assertEqual(Path(workspace, "file.txt").read_text(), "new")


if __name__ == "__main__":
    unittest.main()
