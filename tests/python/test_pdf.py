"""PDF pages, document information and recognition by a host's backend."""

import asyncio
import shutil
import tempfile
import unittest
from pathlib import Path

from roomkit_tools import (
    AccessRefusedError,
    DecodedImage,
    InvalidInputError,
    LimitExceededError,
    OcrTool,
    PdfReadTool,
    ToolIOError,
    UnsupportedResourceError,
    ViewImageTool,
    Workspace,
)
from test_ocr import IMAGES, Backend, block

# Text, a table, a scan, a blank page, and a scan with a stamp.
DOCUMENTS = Path(__file__).resolve().parents[2] / "crates/roomkit-tools-pdf/tests/fixtures"
TABLE = "Item\tQuantity\tPrice\nNotebook\t2\t20.00\nPencil\t1\t10.00"


def sources(result):
    return [(page["number"], page["source"]) for page in result["data"]["pages"]]


class ScopeTests(unittest.IsolatedAsyncioTestCase):
    """The tools that read images and PDFs, in the scope of a Workspace."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        tree = Path(directory.name).resolve()
        self.project, self.extra = tree / "project", tree / "extra"
        self.private = self.project / "private"
        for directory in (self.project, self.extra, self.private):
            directory.mkdir()
            shutil.copy(IMAGES / "page.png", directory)
            shutil.copy(DOCUMENTS / "report.pdf", directory / "page.pdf")

    async def test_a_scoped_workspace_applies_to_images_and_pdfs(self):
        roots, excluded = [(str(self.extra), str(self.extra))], [str(self.private)]
        workspace = Workspace(self.project)
        backend = Backend([block("text")])
        for create, options, name in [
            (ViewImageTool.create, {}, "page.png"),
            (OcrTool.create, {"backend": backend}, "page.png"),
            (PdfReadTool.create, {"ocr_backend": backend}, "page.pdf"),
        ]:
            plain = await create(workspace, **options)
            added, secret = str(self.extra / name), str(self.private / name)
            await plain.call({"path": secret})
            with self.assertRaises(AccessRefusedError):
                await plain.call({"path": added})
            for tool in (
                await create(workspace.scoped(roots, excluded), **options),
                plain.scoped(roots, excluded),
            ):
                with self.subTest(tool=type(tool).__name__):
                    for path in (name, added):
                        result = await tool.call({"path": path})
                        self.assertEqual(result["data"]["path"], path)
                    for path in (f"private/{name}", secret):
                        with self.assertRaises(AccessRefusedError):
                            await tool.call({"path": path})


class PdfReadTests(unittest.IsolatedAsyncioTestCase):
    async def test_schema_text_and_information_without_a_backend(self):
        schema = PdfReadTool.definition()
        self.assertEqual(schema["name"], "pdf_read")
        self.assertEqual(schema["input_schema"]["required"], ["path"])
        tool = await PdfReadTool.create(DOCUMENTS)
        result = await tool.read(Path("report.pdf"))
        data = result["data"]
        self.assertEqual((data["path"], data["page_count"]), ("report.pdf", 5))
        self.assertEqual(data["info"]["title"], "Shipping report")
        self.assertEqual(data["info"]["author"], 'Dépôt "Nord"')
        self.assertIsNone(data["info"]["subject"])
        self.assertEqual(
            sources(result),
            [(1, "document"), (2, "document"), (3, "none"), (4, "none"), (5, "document")],
        )
        self.assertIn("café", data["pages"][0]["text"])
        self.assertEqual(data["pages"][1]["text"], TABLE)
        self.assertEqual((data["truncated"], data["next_offset"]), (False, None))
        self.assertIsNone(data["backend"])
        self.assertIn(f"[page 2]\n{TABLE}\n\n[page 3, no text]\n", result["text"])
        self.assertEqual(await tool.call({"path": "report.pdf"}), result)

    async def test_scans_are_recognized_by_the_host_s_backend(self):
        backend = Backend([block("first"), block("second", score=None)])
        tool = await PdfReadTool.create(DOCUMENTS, ocr_backend=backend)
        result = await tool.read("report.pdf")
        self.assertEqual(sources(result)[2:], [(3, "ocr"), (4, "none"), (5, "document")])
        self.assertEqual(result["data"]["pages"][2]["text"], "first\nsecond")
        self.assertEqual(result["data"]["backend"], backend.identity())
        (image,) = backend.images
        self.assertIsInstance(image, DecodedImage)
        self.assertEqual((image.mime, image.width, image.height), ("image/png", 1700, 2200))
        self.assertEqual(len(image.pixels), 1700 * 2200 * 3)
        # The stamp hides the scan unless the caller asks.
        result = await tool.read("report.pdf", offset=5, ocr=True)
        self.assertEqual(sources(result), [(5, "ocr")])

    async def test_bounds_say_where_to_continue(self):
        backend = Backend([block("text")])
        tool = await PdfReadTool.create(DOCUMENTS, ocr_backend=backend, max_ocr_pages=2)
        for arguments, pages, following in [
            ({"limit": 2}, [1, 2], 3),
            ({"offset": 4}, [4, 5], None),
            ({"ocr": True}, [1, 2], 3),
        ]:
            with self.subTest(arguments=arguments):
                data = (await tool.read("report.pdf", **arguments))["data"]
                self.assertEqual([page["number"] for page in data["pages"]], pages)
                self.assertEqual(data["next_offset"], following)
                self.assertEqual(data["truncated"], following is not None)

    async def test_refusals(self):
        backend = Backend()
        tool = await PdfReadTool.create(DOCUMENTS, ocr_backend=backend, max_timeout_ms=60_000)
        for arguments, error in [
            ({"path": "missing.pdf"}, InvalidInputError),
            ({"path": "report.pdf", "offset": 0}, InvalidInputError),
            ({"path": "report.pdf", "offset": 6}, InvalidInputError),
            ({"path": "report.pdf", "timeout_ms": 60_001}, InvalidInputError),
            ({"path": "report.pdf", "password": "x"}, InvalidInputError),
            ({"path": __file__}, AccessRefusedError),
            ({"path": "."}, UnsupportedResourceError),
        ]:
            with self.subTest(arguments=arguments), self.assertRaises(error):
                await tool.call(arguments)
        self.assertEqual(backend.images, [])
        with self.assertRaisesRegex(InvalidInputError, "OCR backend"):
            await (await PdfReadTool.create(DOCUMENTS)).read("report.pdf", ocr=True)
        with self.assertRaises(LimitExceededError):
            await (await PdfReadTool.create(DOCUMENTS, max_file_bytes=9)).read("report.pdf")
        with self.assertRaises(UnsupportedResourceError):
            here = Path(__file__)
            await (await PdfReadTool.create(here.parent)).read(here.name)
        with self.assertRaises(ToolIOError):
            await PdfReadTool.create("")
        with self.assertRaises(InvalidInputError):
            await PdfReadTool.create(DOCUMENTS, max_pages=0)
        backend.identity = lambda: {"provider": "", "model": "pixels", "revision": None}
        with self.assertRaises(InvalidInputError):
            await PdfReadTool.create(DOCUMENTS, ocr_backend=backend)

    async def test_a_failed_recognition_keeps_the_pages_read_before_it(self):
        for error in [RuntimeError("engine"), TimeoutError("the engine's own")]:
            backend = Backend(error=error)
            tool = await PdfReadTool.create(DOCUMENTS, ocr_backend=backend)
            data = (await tool.read("report.pdf"))["data"]
            self.assertEqual((len(data["pages"]), data["next_offset"]), (2, 3))
            with self.assertRaises(type(error)) as raised:
                await tool.read("report.pdf", offset=3)
            self.assertIs(raised.exception, error)
        tool = await PdfReadTool.create(DOCUMENTS, ocr_backend=Backend(["text"]))
        with self.assertRaises(UnsupportedResourceError):
            await tool.read("report.pdf", offset=3)

    async def test_the_deadline_and_cancellation_end_a_recognition_and_free_its_slot(self):
        for cancelled in [True, False]:
            backend = Backend(None)
            tool = await PdfReadTool.create(DOCUMENTS, ocr_backend=backend)
            timeout_ms = 60_000 if cancelled else 2000
            calls = []
            for _ in range(2):
                backend.started.clear()
                call = tool.read("report.pdf", offset=3, timeout_ms=timeout_ms)
                calls.append(asyncio.create_task(call))
                await asyncio.wait_for(backend.started.wait(), 10)
            # Two calls at a time, and the wait counts in the deadline.
            with self.assertRaisesRegex(LimitExceededError, "pdf_read deadline exceeded"):
                await tool.read("report.pdf", timeout_ms=20)
            for call in calls:
                if cancelled:
                    call.cancel()
                with self.assertRaises(asyncio.CancelledError if cancelled else LimitExceededError):
                    await call
            self.assertEqual(backend.cancelled, 2)
            self.assertEqual(len((await tool.read("report.pdf", limit=2))["data"]["pages"]), 2)


if __name__ == "__main__":
    unittest.main()
