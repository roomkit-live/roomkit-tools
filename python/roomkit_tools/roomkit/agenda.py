"""Read-only calendar and reminder adapters for RoomKit."""

from ..agenda import AgendaTool, RemindersTool
from ._adapter import _ToolAdapter


class GetAgenda(_ToolAdapter[AgendaTool]):
    """Read events from the selected calendar."""

    _tool_type = AgendaTool


class GetReminders(_ToolAdapter[RemindersTool]):
    """Read open reminders from the selected provider."""

    _tool_type = RemindersTool
