"""Weather for RoomKit tools lists."""

from ..weather import WeatherTool
from ._adapter import _ToolAdapter


class GetWeather(_ToolAdapter[WeatherTool]):
    """A weather tool using the host's provider and default location."""

    _tool_type = WeatherTool
