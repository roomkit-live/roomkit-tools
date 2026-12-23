"""The names of the saved secrets in a RoomKit tool list."""

from ..secrets import ListSecretsTool
from ._adapter import _ToolAdapter


class ListSecrets(_ToolAdapter[ListSecretsTool]):
    """List the secrets that a model can name, without any value."""

    _tool_type = ListSecretsTool
