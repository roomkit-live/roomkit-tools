"""Standalone OCR with bundled engines and host-provided backends."""

import asyncio
import inspect
import json
import unittest
from dataclasses import replace
from pathlib import Path

from roomkit_tools import (
    AccessRefusedError,
    DecodedImage,
    InvalidInputError,
    LimitExceededError,
    LlamaOcr,
    OcrTool,
    ReadTool,
    RustoOcr,
    ToolIOError,
    UnsupportedResourceError,
)

IMAGES = Path(__file__).resolve().parents[1] / "fixtures/ocr"
PAGE = (
    "<|det|>title [24, 104, 198, 193]<|/det|>Shipping report\n"
    "<|det|>text [24, 231, 443, 323]<|/det|>Order 1042: 2 notebooks and 1 pencil."
)


def block(text, *, score=0.5, x=1.0, y=2.0):
    return {"text": text, "score": score, "polygon": [{"x": x, "y": y}] * 4}


class Backend:
    """A host's backend in plain Python; without blocks, its calls never end."""

    def __init__(self, blocks=(), *, error=None):
        self.blocks = blocks
        self.error = error
        self.images = []
        self.started = asyncio.Event()
        self.cancelled = 0

    def identity(self):
        return {"provider": "fixture", "model": "pixels", "revision": None}

    async def recognize(self, image):
        self.images.append(image)
        self.started.set()
        if self.error is not None:
            raise self.error
        if self.blocks is None:
            try:
                await asyncio.Event().wait()
            except asyncio.CancelledError:
                self.cancelled += 1
                raise
        return list(self.blocks)


class OcrTests(unittest.IsolatedAsyncioTestCase):
    def test_bundled_engine_preserves_the_preview_import(self):
        from roomkit_tools_ocr_rusto import RustoOcr as PreviewRustoOcr

        self.assertIs(PreviewRustoOcr, RustoOcr)
        self.assertEqual(RustoOcr(IMAGES).identity()["provider"], "rusto")

    async def test_selection_schema_and_host_backend(self):
        self.assertEqual(ReadTool.definition()["name"], "read")
        schema = OcrTool.definition()
        self.assertEqual(schema["name"], "ocr")
        self.assertEqual(schema["input_schema"]["required"], ["path"])
        self.assertFalse(schema["input_schema"]["additionalProperties"])
        self.assertIn("blocks", schema["output_schema"]["properties"])
        backend = Backend([block("first"), block("second", score=None), block("third")])
        tool = await OcrTool.create(IMAGES, backend=backend, max_blocks=2)
        result = await tool.ocr(Path("page.png"), rotation_degrees=90)
        data = result["data"]
        self.assertEqual(data["text"], "first\nsecond")
        self.assertEqual(data["blocks"], [block("first"), block("second", score=None)])
        self.assertEqual((data["truncated"], data["omitted_blocks"]), (True, 1))
        self.assertEqual(data["backend"], backend.identity())
        self.assertTrue(result["text"].endswith("first\nsecond"))
        # The backend gets the oriented pixels, not a path.
        (image,) = backend.images
        self.assertIsInstance(image, DecodedImage)
        self.assertEqual((image.mime, image.orientation_applied), ("image/png", False))
        self.assertEqual((image.original_width, image.original_height), (1400, 400))
        self.assertEqual((image.width, image.height), (400, 1400))
        self.assertEqual((data["width"], data["height"]), (400, 1400))
        self.assertEqual(len(image.pixels), 400 * 1400 * 3)
        self.assertNotIn("pixels", repr(image))

    async def test_refusals_precede_the_backend(self):
        backend = Backend()
        tool = await OcrTool.create(IMAGES, backend=backend, max_timeout_ms=30_000)
        for arguments, error in [
            ({"path": "page.png", "rotation_degrees": 45}, InvalidInputError),
            ({"path": "page.png", "timeout_ms": 30_001}, InvalidInputError),
            ({"path": "page.png", "unknown": True}, InvalidInputError),
            ({"path": "page.png", "expected_revision": "sha256:" + "0" * 64}, AccessRefusedError),
            ({"path": __file__}, AccessRefusedError),
        ]:
            with self.subTest(arguments=arguments), self.assertRaises(error):
                await tool.call(arguments)
        small = await OcrTool.create(IMAGES, backend=backend, max_file_bytes=1)
        with self.assertRaises(LimitExceededError):
            await small.ocr("page.png")
        self.assertEqual(backend.images, [])
        with self.assertRaises(ToolIOError):
            await OcrTool.create("", backend=backend)
        with self.assertRaises(InvalidInputError):
            await OcrTool.create(IMAGES, backend=backend, max_blocks=0)
        backend.identity = lambda: {"provider": "", "model": "pixels", "revision": None}
        with self.assertRaises(InvalidInputError):
            await OcrTool.create(IMAGES, backend=backend)

    async def test_invalid_blocks_are_refused_and_a_backend_s_errors_are_its_own(self):
        for invalid in [
            block("score", score=float("nan")),
            block("score", score=2),
            block("outside", x=1401),
            {"text": "no polygon"},
            "text",
        ]:
            tool = await OcrTool.create(IMAGES, backend=Backend([invalid]))
            with self.subTest(invalid=invalid), self.assertRaises(UnsupportedResourceError):
                await tool.ocr("page.png")
        for error in [RuntimeError("engine"), TimeoutError("the engine's own")]:
            backend = Backend(error=error)
            tool = await OcrTool.create(IMAGES, backend=backend)
            with self.assertRaises(type(error)) as raised:
                await tool.ocr("page.png")
            self.assertIs(raised.exception, error)
            # A failure leaves the tool usable.
            backend.error = None
            self.assertEqual((await tool.ocr("page.png"))["data"]["blocks"], [])

    async def test_the_deadline_and_cancellation_end_the_recognition_and_free_the_tool(self):
        for cancelled in [True, False]:
            backend = Backend(None)
            tool = await OcrTool.create(IMAGES, backend=backend)
            call = asyncio.create_task(
                tool.ocr("page.png", timeout_ms=60_000 if cancelled else 1000)
            )
            await asyncio.wait_for(backend.started.wait(), 10)
            # One call at a time, and the wait counts in the deadline.
            with self.assertRaisesRegex(LimitExceededError, "ocr deadline exceeded"):
                await tool.ocr("page.png", timeout_ms=20)
            self.assertEqual(len(backend.images), 1)
            if cancelled:
                call.cancel()
            with self.assertRaises(asyncio.CancelledError if cancelled else LimitExceededError):
                await call
            self.assertEqual(backend.cancelled, 1)
            backend.blocks = [block("next")]
            self.assertEqual((await tool.ocr("page.png"))["data"]["text"], "next")


class LlamaServer:
    """A local stand-in for llama-server; no completion leaves the client waiting."""

    def __init__(self, completion=None, *, stop_type="eos", status=200):
        self.completion = completion
        self.stop_type = stop_type
        self.status = status
        self.seen = []
        self.started = asyncio.Event()
        self.left = asyncio.Event()

    async def __aenter__(self):
        self.server = await asyncio.start_server(self.serve, "127.0.0.1", 0)
        self.endpoint = f"http://127.0.0.1:{self.server.sockets[0].getsockname()[1]}"
        return self

    async def __aexit__(self, *_):
        self.server.close()
        await self.server.wait_closed()

    async def serve(self, reader, writer):
        head = (await reader.readuntil(b"\r\n\r\n")).decode()
        headers = dict(line.lower().split(": ", 1) for line in head.splitlines()[1:] if line)
        body = await reader.readexactly(int(headers.get("content-length", 0)))
        path = head.split()[1]
        self.seen.append((path, headers, body))
        if path == "/props":
            answer = {"media_marker": "<__media__>", "modalities": {"vision": True}}
        else:
            self.started.set()
            answer = {"content": self.completion, "stop_type": self.stop_type, "truncated": False}
            if self.completion is None:
                await reader.read()
                self.left.set()
                writer.close()
                return
        data = json.dumps(answer).encode()
        writer.write(
            f"HTTP/1.1 {self.status} Fixture\r\nConnection: close\r\n"
            f"Content-Length: {len(data)}\r\n\r\n".encode()
            + data
        )
        await writer.drain()
        writer.close()


class LlamaOcrTests(unittest.IsolatedAsyncioTestCase):
    async def test_recognition_through_the_tool(self):
        async with LlamaServer(PAGE) as server:
            backend = LlamaOcr(server.endpoint, model_name="scanner", max_tokens=99, api_key="key")
            tool = await OcrTool.create(IMAGES, backend=backend, max_blocks=1)
            data = (await tool.ocr("page.png"))["data"]
        self.assertEqual(data["text"], "Shipping report")
        self.assertEqual((data["truncated"], data["omitted_blocks"]), (True, 1))
        self.assertEqual(
            data["backend"], {"provider": "llama", "model": "scanner", "revision": None}
        )
        left, top = data["blocks"][0]["polygon"][0].values()
        self.assertAlmostEqual(left, 24 / 999 * data["width"], places=3)
        self.assertAlmostEqual(top, 104 / 999 * data["height"], places=3)
        self.assertEqual([path for path, _, _ in server.seen], ["/props", "/completion"])
        self.assertTrue(all(h["authorization"] == "bearer key" for _, h, _ in server.seen))
        request = json.loads(server.seen[1][2])
        self.assertEqual(request["prompt"]["prompt_string"], "<__media__>document parsing.")
        self.assertEqual(request["n_predict"], 99)

    async def test_failures_keep_their_types(self):
        for server, error in [
            (LlamaServer(PAGE, stop_type="limit"), LimitExceededError),
            (LlamaServer("No position"), UnsupportedResourceError),
            (LlamaServer(f"{PAGE}\n" * 3), UnsupportedResourceError),
            (LlamaServer(PAGE, status=401), AccessRefusedError),
        ]:
            async with server:
                tool = await OcrTool.create(IMAGES, backend=LlamaOcr(server.endpoint))
                with self.subTest(error=error), self.assertRaises(error):
                    await tool.ocr("page.png")
        with self.assertRaises(ToolIOError):
            await tool.ocr("page.png")

    async def test_cancelling_the_task_leaves_the_server(self):
        async with LlamaServer() as server:
            tool = await OcrTool.create(IMAGES, backend=LlamaOcr(server.endpoint))
            call = asyncio.create_task(tool.ocr("page.png"))
            await asyncio.wait_for(server.started.wait(), 10)
            call.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await call
            await asyncio.wait_for(server.left.wait(), 10)

    async def test_invalid_configuration_is_refused_at_construction(self):
        endpoint = "http://127.0.0.1:8080"
        for create in [
            lambda: LlamaOcr("127.0.0.1:8080"),
            lambda: LlamaOcr(endpoint, model_name=""),
            lambda: LlamaOcr(endpoint, max_tokens=0),
            lambda: LlamaOcr(endpoint, api_key=""),
        ]:
            with self.assertRaises(InvalidInputError):
                create()

    async def test_a_host_can_recognize_its_own_image(self):
        async with LlamaServer(PAGE) as server:
            backend = LlamaOcr(server.endpoint)
            self.assertEqual(backend.identity()["model"], "unlimited-ocr")
            image = DecodedImage("image/png", 4, 2, False, 4, 2, b"\xff" * 24)
            first, second = await backend.recognize(image)
            self.assertEqual((first["text"], first["score"]), ("Shipping report", None))
            self.assertEqual(len(second["polygon"]), 4)
            with self.assertRaises(InvalidInputError):
                await backend.recognize(replace(image, width=5))


class NamedParametersTests(unittest.TestCase):
    """Each limit is a named keyword, the fields of Rust's OcrLimits: a misspelled one
    fails when it is passed, as any Python keyword."""

    def test_ocr_tool_create_names_every_limit(self):
        self.assertEqual(
            list(inspect.signature(OcrTool.create).parameters),
            [
                "root",
                "backend",
                "max_file_bytes",
                "max_dimension",
                "max_pixels",
                "max_decode_bytes",
                "max_output_bytes",
                "max_blocks",
                "default_timeout_ms",
                "max_timeout_ms",
            ],
        )
