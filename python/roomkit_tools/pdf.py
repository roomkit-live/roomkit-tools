"""PDF reading in Rust; scanned pages are recognized by the host's OCR backend."""

from __future__ import annotations

import asyncio
import json
import os
from typing import Any, Self

from . import _native
from .image import DecodedImage
from .ocr import OcrBackend
from .workspace import Workspace


class PdfReadTool:
    """Read local PDFs page by page: text, page count and document information.

    Without ocr_backend, pages without text, such as scans, come back empty.
    With one, such as RustoOcr or LlamaOcr, they are rendered and recognized;
    each page says where its text comes from. Documents are read with sealwax,
    within bounds meant for untrusted files. A tool runs two calls at a time.
    """

    def __init__(self, native: _native._PdfReadTool, ocr_backend: OcrBackend | None = None) -> None:
        self._native = native
        self._ocr_backend = ocr_backend

    @classmethod
    async def create(
        cls,
        root: str | os.PathLike[str],
        *,
        ocr_backend: OcrBackend | None = None,
        max_file_bytes: int | None = None,
        max_pages: int | None = None,
        max_output_bytes: int | None = None,
        max_ocr_pages: int | None = None,
        max_render_pixels: int | None = None,
        max_image_pixels: int | None = None,
        default_timeout_ms: int | None = None,
        max_timeout_ms: int | None = None,
    ) -> Self:
        """Resolve the root; omitted host bounds use Rust defaults."""
        limits = {
            "max_file_bytes": max_file_bytes,
            "max_pages": max_pages,
            "max_output_bytes": max_output_bytes,
            "max_ocr_pages": max_ocr_pages,
            "max_render_pixels": max_render_pixels,
            "max_image_pixels": max_image_pixels,
            "default_timeout_ms": default_timeout_ms,
            "max_timeout_ms": max_timeout_ms,
        }
        token = _native._Cancellation()
        try:
            native = await _native._PdfReadTool.create(
                os.fspath(root),
                None if ocr_backend is None else json.dumps(ocr_backend.identity()),
                json.dumps({key: value for key, value in limits.items() if value is not None}),
                token,
            )
        finally:
            token.cancel()
        tool = cls(native, ocr_backend)
        if isinstance(root, Workspace):
            return tool.scoped(root._roots, root._excluded)
        return tool

    def scoped(self, roots: list[tuple[str, str]], excluded: list[str]) -> Self:
        """Keep this tool's limits with host-authorized (canonical, accepted) roots."""
        return type(self)(self._native.scoped(roots, excluded), self._ocr_backend)

    @staticmethod
    def definition() -> dict[str, Any]:
        """Input/output schemas derived from the actual Rust types."""
        return json.loads(_native._PdfReadTool.definition_json())

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Return complete pages, and next_offset while some remain.

        A page that fails after others were read ends the call before it: the
        next call reports the failure.
        """
        arguments_json = json.dumps(arguments, allow_nan=False)
        token = _native._Cancellation()
        reading = None
        try:
            async with asyncio.timeout(self._native.timeout(arguments_json)) as deadline:
                step = await self._native.read(arguments_json, token)
                while not isinstance(step, str):
                    reading, image = step
                    try:
                        blocks = await self._ocr_backend.recognize(DecodedImage(*image))
                    except Exception:
                        # The pages read are kept: the next call reports the failure.
                        step = reading.partial()
                        if step is None:
                            raise
                        break
                    step = await reading.recognized(
                        json.dumps(self._ocr_backend.identity()), json.dumps(blocks), token
                    )
                return json.loads(step)
        except TimeoutError:
            if not deadline.expired():
                raise
            raise _native.LimitExceededError("Limit exceeded: pdf_read deadline exceeded") from None
        finally:
            token.cancel()
            if reading is not None:
                reading.close()

    async def read(
        self,
        path: str | os.PathLike[str],
        *,
        offset: int = 1,
        limit: int | None = None,
        ocr: bool = False,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        """Read from page offset; ocr recognizes the pages that have text too."""
        return await self.call(
            {
                "path": os.fspath(path),
                "offset": offset,
                "limit": limit,
                "ocr": ocr,
                "timeout_ms": timeout_ms,
            }
        )
