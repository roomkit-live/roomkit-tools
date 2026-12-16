"""RoomKit can expose review requests without granting scheduling authority."""

from ..automations import AutomationTool
from ._adapter import _ToolAdapter


class ManageAutomations(_ToolAdapter[AutomationTool]):
    """Expose only the read and proposal interface."""

    _tool_type = AutomationTool
