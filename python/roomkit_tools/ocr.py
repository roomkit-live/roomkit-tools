"""Selectable OCR facade with RustO and llama-server recognition backends."""

from __future__ import annotations

import asyncio
import json
import os
from pathlib import Path
from typing import Any, Protocol, Self

from . import _native
from .image import DecodedImage
from .workspace import Workspace


class OcrBackend(Protocol):
    """A host-selected recognition engine, which owns its models and its workers.

    Keep blocking work off the event loop, and do not silently rotate the image
    or contact a service the host did not configure.
    """

    def identity(self) -> dict[str, Any]:
        """Stable provider, model and revision (or None), reported with each result.

        Read again after a recognition, which may have loaded the models.
        """
        ...

    async def recognize(self, image: DecodedImage) -> list[dict[str, Any]]:
        """Recognize complete blocks, in reading order.

        A block has a text, a score in 0..1 or None, and a polygon: four corners
        {"x", "y"} in the image's pixels. The tool cancels this call at its
        deadline and when its own caller is cancelled.
        """
        ...


class LlamaOcr:
    """Recognition by a vision model the host serves with llama.cpp's llama-server.

    endpoint is the base URL of a server running Unlimited-OCR (version 1) with
    its projector, for example http://127.0.0.1:8080. It is the only origin
    contacted, private or not, without redirects or proxy environment, and
    images are sent to it. api_key is the key the server was started with.
    Nothing is downloaded or started; construction does no I/O.

    A transcription over max_tokens, with text at no position or repeating
    itself fails instead of returning a partial result. Cancellation and the
    deadline close the connection, which stops the server's generation.
    """

    def __init__(
        self,
        endpoint: str,
        *,
        model_name: str = "unlimited-ocr",
        max_tokens: int = 8192,
        api_key: str | None = None,
    ) -> None:
        config = {"endpoint": endpoint, "model_name": model_name, "max_tokens": max_tokens}
        self._native = _native._LlamaOcr(json.dumps(config, allow_nan=False), api_key)

    def identity(self) -> dict[str, Any]:
        """The provider llama and the configured model name."""
        return json.loads(self._native.identity_json())

    async def recognize(self, image: DecodedImage) -> list[dict[str, Any]]:
        """Transcribe an image with the server's model; blocks have no score."""
        token = _native._Cancellation()
        try:
            return json.loads(await self._native.recognize(image, token))
        finally:
            token.cancel()


class RustoOcr:
    """PP-OCRv6 recognition on CPU, with private worker pools.

    models contains det.onnx, rec.onnx and dict.txt, loaded on the first call's
    worker. Files must be trusted and unchanged during loading. No downloads or
    global environment changes occur. Calls across all tools sharing this
    backend run one at a time, and a cancelled inference keeps its turn until
    it ends.
    """

    def __init__(
        self,
        models: str | os.PathLike[str],
        *,
        model_name: str = "ppocrv6",
        threads: int = 2,
        detection_max_edge: int = 960,
    ) -> None:
        root = Path(models).absolute()
        self._native = _native._RustoOcr(
            json.dumps(
                {
                    "models": str(root),
                    "model_name": model_name,
                    "threads": threads,
                    "detection_max_edge": detection_max_edge,
                },
                allow_nan=False,
            )
        )

    def identity(self) -> dict[str, Any]:
        """The provider rusto, the model name and, once loaded, the files' fingerprint."""
        return json.loads(self._native.identity_json())

    async def recognize(self, image: DecodedImage) -> list[dict[str, Any]]:
        """Recognize the lines of an image, with their scores."""
        token = _native._Cancellation()
        try:
            return json.loads(await self._native.recognize(image, token))
        finally:
            token.cancel()


class OcrTool:
    """Standalone OCR using an explicit host backend; no default model downloads.

    The tool reads, decodes and bounds in Rust; the backend recognizes the
    decoded image. A tool runs one call at a time.
    """

    def __init__(self, native: _native._OcrTool, backend: OcrBackend) -> None:
        self._native = native
        self._backend = backend

    @classmethod
    async def create(
        cls,
        root: str | os.PathLike[str],
        *,
        backend: OcrBackend,
        max_file_bytes: int | None = None,
        max_dimension: int | None = None,
        max_pixels: int | None = None,
        max_decode_bytes: int | None = None,
        max_output_bytes: int | None = None,
        max_blocks: int | None = None,
        default_timeout_ms: int | None = None,
        max_timeout_ms: int | None = None,
    ) -> Self:
        """Bind a workspace to a backend; omitted bounds use Rust defaults."""
        limits = {
            "max_file_bytes": max_file_bytes,
            "max_dimension": max_dimension,
            "max_pixels": max_pixels,
            "max_decode_bytes": max_decode_bytes,
            "max_output_bytes": max_output_bytes,
            "max_blocks": max_blocks,
            "default_timeout_ms": default_timeout_ms,
            "max_timeout_ms": max_timeout_ms,
        }
        token = _native._Cancellation()
        try:
            native = await _native._OcrTool.create(
                os.fspath(root),
                json.dumps(backend.identity()),
                json.dumps({key: value for key, value in limits.items() if value is not None}),
                token,
            )
        finally:
            token.cancel()
        tool = cls(native, backend)
        if isinstance(root, Workspace):
            return tool.scoped(root._roots, root._excluded)
        return tool

    def scoped(self, roots: list[tuple[str, str]], excluded: list[str]) -> Self:
        """Keep this tool's limits with host-authorized (canonical, accepted) roots."""
        return type(self)(self._native.scoped(roots, excluded), self._backend)

    @staticmethod
    def definition() -> dict[str, Any]:
        """Input/output schemas derived from roomkit-tools-ocr's actual Rust types."""
        return json.loads(_native.ocr_definition_json())

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Return bounded text/blocks; scores do not guarantee transcription accuracy."""
        arguments_json = json.dumps(arguments, allow_nan=False)
        token = _native._Cancellation()
        page = None
        try:
            async with asyncio.timeout(self._native.timeout(arguments_json)) as deadline:
                page, image = await self._native.load(arguments_json, token)
                blocks = await self._backend.recognize(DecodedImage(*image))
                identity = self._backend.identity()
                return json.loads(page.output(json.dumps(identity), json.dumps(blocks)))
        except TimeoutError:
            if not deadline.expired():
                raise
            raise _native.LimitExceededError("Limit exceeded: ocr deadline exceeded") from None
        finally:
            token.cancel()
            if page is not None:
                page.close()

    async def ocr(
        self,
        path: str | os.PathLike[str],
        *,
        rotation_degrees: int = 0,
        expected_revision: str | None = None,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        """Transcribe one static image; rotation is clockwise after EXIF orientation."""
        return await self.call(
            {
                "path": os.fspath(path),
                "rotation_degrees": rotation_degrees,
                "expected_revision": expected_revision,
                "timeout_ms": timeout_ms,
            }
        )
