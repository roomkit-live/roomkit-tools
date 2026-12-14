"""Step-by-step recipes with host-owned storage and native validation."""

from __future__ import annotations

import json
from copy import deepcopy
from typing import Any, Protocol, Self

from . import _native


class RecipeBackend(Protocol):
    """Fast local storage bound to a single conversation by the host."""

    def load(self) -> dict[str, Any] | None:
        """Return the current recipe and progress, or None when expired."""
        ...

    def save(self, recipe: dict[str, Any]) -> None:
        """Atomically replace the recipe, preserving the old one on failure."""
        ...


class MemoryRecipeBackend:
    """Keep one independent in-memory recipe."""

    def __init__(self) -> None:
        self._recipe: dict[str, Any] | None = None

    def load(self) -> dict[str, Any] | None:
        return deepcopy(self._recipe)

    def save(self, recipe: dict[str, Any]) -> None:
        self._recipe = deepcopy(recipe)


class RecipeTool:
    """Create and navigate a recipe. The host supplies the storage backend."""

    def __init__(self, *, backend: RecipeBackend) -> None:
        self._backend = backend

    @classmethod
    async def create(cls, *, backend: RecipeBackend) -> Self:
        return cls(backend=backend)

    @staticmethod
    def definition() -> dict[str, Any]:
        definition: dict[str, Any] = json.loads(_native._RecipeContract.definition_json())
        return definition

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        # No await across read, validation and write. A touch on the host's
        # event loop cannot advance a step in the middle of a voice command.
        current = None if arguments.get("action") == "create" else self._backend.load()
        text, write = _native._RecipeContract.apply(
            json.dumps(arguments, allow_nan=False),
            json.dumps(current, allow_nan=False) if current is not None else None,
        )
        data = json.loads(text)
        if write:
            self._backend.save(deepcopy(data))
        return {"data": data, "text": text}

    async def manage_recipe(
        self,
        action: str,
        *,
        title: str | None = None,
        servings: int | None = None,
        ingredients: list[str] | None = None,
        steps: list[str] | None = None,
        step: int | None = None,
    ) -> dict[str, Any]:
        """Provide content once with create. Subsequent actions read fresh progress."""
        return await self.call(
            {
                "action": action,
                "title": title,
                "servings": servings,
                "ingredients": ingredients,
                "steps": steps,
                "step": step,
            }
        )
