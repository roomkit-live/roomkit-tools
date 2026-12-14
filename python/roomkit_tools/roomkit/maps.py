"""Point-to-point routing in a RoomKit tool list."""

from ..maps import RouteTool
from ._adapter import _ToolAdapter


class GetRoute(_ToolAdapter[RouteTool]):
    """Route using the host's configured service."""

    _tool_type = RouteTool
