"""Explicit host-owned scopes for tools that operate on the same directory."""

from __future__ import annotations

import copy
import os
from typing import Self

from . import _native


class Workspace(os.PathLike[str]):
    """An absolute root and a shared Rust mutation lock, initialized lazily.

    Pass the same object as root to Write/Edit/Patch/Move/Copy/MakeDirectory/Trash
    or their standalone tools to serialize their mutations. The tools that read
    files, images and PDFs also accept it, with the scope scoped() gives it;
    reads do not acquire the mutation lock. Construction does not resolve the
    directory or open files. The directory must exist on first use. Failures
    can be retried, and the object can be used across event loops. Separate
    Workspace objects, tools constructed from plain paths, and external editors
    do not share this lock.
    """

    def __init__(self, root: str | os.PathLike[str]) -> None:
        path = os.fspath(root)
        if not path:
            raise _native.InvalidInputError("root must not be empty")
        self._path = os.path.abspath(path)
        self._native = _native._Workspace(self._path)
        self._roots: list[tuple[str, str]] = []
        self._excluded: list[str] = []

    def scoped(self, roots: list[tuple[str, str]], excluded: list[str]) -> Self:
        """Share the mutation lock with additional (canonical, accepted) roots.

        Both paths in each pair are absolute and chosen by the host. Exclusions
        apply to protected directories at or below each root. An explicit extra
        root can grant access to a single directory beneath an excluded tree.
        """
        result = copy.copy(self)
        result._roots = list(roots)
        result._excluded = list(excluded)
        result._native = self._native.scoped(roots, excluded)
        return result

    def __fspath__(self) -> str:
        """Return the absolute path captured at construction."""
        return self._path
