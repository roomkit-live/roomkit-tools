"""Optional RustO recognition backend for the ocr tool of roomkit-tools."""

from __future__ import annotations

import json
import os
from pathlib import Path
from typing import Any

from roomkit_tools import DecodedImage

from . import _native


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
        self._native = _native.RustoOcr(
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
        token = _native.Cancellation()
        try:
            return json.loads(await self._native.recognize(image, token))
        finally:
            token.cancel()


__all__ = ["RustoOcr"]
