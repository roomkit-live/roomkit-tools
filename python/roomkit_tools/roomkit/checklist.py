"""Checklist adapter for a single host-selected conversation."""

from ..checklist import ChecklistTool
from ._adapter import _ToolAdapter


class ManageChecklist(_ToolAdapter[ChecklistTool]):
    """Use one configured ChecklistTool per conversation."""

    _tool_type = ChecklistTool
