"""Smart home status and optional controls in a RoomKit tool list."""

from ..home import HomeStatusTool
from ..home_control import HomeControlTool
from ._adapter import _ToolAdapter


class GetHomeStatus(_ToolAdapter[HomeStatusTool]):
    """Read the assistant's configured smart home source."""

    _tool_type = HomeStatusTool


class ControlHomeDevice(_ToolAdapter[HomeControlTool]):
    """Control an explicitly authorized light or switch."""

    _tool_type = HomeControlTool
