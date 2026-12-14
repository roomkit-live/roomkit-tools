"""RoomKit adapters for clock tools."""

from ..clock import ConvertTimeTool, CurrentTimeTool, DateInfoTool
from ._adapter import _ToolAdapter


class GetCurrentTime(_ToolAdapter[CurrentTimeTool]):
    """Simultaneous local and world clock readings."""

    _tool_type = CurrentTimeTool


class GetDateInfo(_ToolAdapter[DateInfoTool]):
    """Date and ISO week information."""

    _tool_type = DateInfoTool


class ConvertTime(_ToolAdapter[ConvertTimeTool]):
    """Convert a specific time between two zones."""

    _tool_type = ConvertTimeTool
