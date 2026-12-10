"""RoomKit tools that change files under a shared mutation workspace."""

from __future__ import annotations

from ..fs import CopyTool, EditTool, MakeDirectoryTool, MoveTool, PatchTool, TrashTool, WriteTool
from ._adapter import _ToolAdapter


class Write(_ToolAdapter[WriteTool]):
    """A built WriteTool, selectable in RoomKit's tools list.

    Build Write, Edit, Patch and the other mutation tools from the same
    Workspace to serialize their mutations:
    ``Write(await WriteTool.create(workspace))``. See WriteTool for
    overwrite/revision and cancellation semantics.
    """

    _tool_type = WriteTool


class Edit(_ToolAdapter[EditTool]):
    """A built EditTool, selectable in RoomKit's tools list.

    Build Write and Edit from the same Workspace to serialize their mutations.
    See EditTool for matching rules; a cancelled commit may still finish.
    """

    _tool_type = EditTool


class Patch(_ToolAdapter[PatchTool]):
    """A built PatchTool, selectable in RoomKit's tools list.

    Build Patch, Write and Edit from the same Workspace for shared
    serialization. dry_run defaults to true. Inspect completed, applied and
    failure before reporting success; a batch has no multi-file rollback. See
    PatchTool for bounds and exact-content checks.
    """

    _tool_type = PatchTool


class Move(_ToolAdapter[MoveTool]):
    """A built MoveTool, selectable in RoomKit's tools list.

    ``Move(await MoveTool.create(workspace))``: build it from the Workspace
    the other mutation tools share. An existing destination is refused, never
    replaced. See MoveTool for moves across filesystems and their bounds.
    """

    _tool_type = MoveTool


class Copy(_ToolAdapter[CopyTool]):
    """A built CopyTool, selectable in RoomKit's tools list.

    Build it from the shared Workspace. An existing destination is refused,
    never replaced; a copy past its bounds or cancelled leaves nothing. See
    CopyTool for its bounds.
    """

    _tool_type = CopyTool


class MakeDirectory(_ToolAdapter[MakeDirectoryTool]):
    """A built MakeDirectoryTool, selectable in RoomKit's tools list.

    Build it from the shared Workspace. A directory already there is no
    error; a file at the path is refused.
    """

    _tool_type = MakeDirectoryTool


class Trash(_ToolAdapter[TrashTool]):
    """A built TrashTool, selectable in RoomKit's tools list.

    Build it from the shared Workspace. It puts an entry in the system's
    trash and never deletes one; where there is no usable trash the call
    fails. See TrashTool for each system's trash.
    """

    _tool_type = TrashTool
