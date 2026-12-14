"""Recipe navigation in a RoomKit tool list."""

from ..recipe import RecipeTool
from ._adapter import _ToolAdapter


class ManageRecipe(_ToolAdapter[RecipeTool]):
    """Navigate the recipe for the current host scope."""

    _tool_type = RecipeTool
