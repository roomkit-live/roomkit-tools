"""Read or propose changes to watches in a private host scope."""

from ..watches import WatchTool
from ._adapter import _ToolAdapter


class ManageWatches(_ToolAdapter[WatchTool]):
    """This adapter has no authority to approve or sample a watch."""

    _tool_type = WatchTool
