"""Shared asyncio iteration over native, pull-driven event sources."""

from __future__ import annotations

import json
from typing import Any, Self

from . import _native


class _EventStream:
    _native: _native._EventStream

    def __aiter__(self) -> Self:
        return self

    async def __anext__(self) -> dict[str, Any]:
        body = await self._native.next()
        if body is None:
            raise StopAsyncIteration
        return json.loads(body)

    def close(self) -> None:
        """Stop sampling, release the source, and wake a pending read."""
        self._native.close()
