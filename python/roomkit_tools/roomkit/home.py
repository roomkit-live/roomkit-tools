"""Smart home status in a RoomKit tool list."""

from ..home import HomeStatusTool
from ._adapter import _ToolAdapter


class GetHomeStatus(_ToolAdapter[HomeStatusTool]):
    """Read the assistant's configured smart home source."""

    _tool_type = HomeStatusTool
