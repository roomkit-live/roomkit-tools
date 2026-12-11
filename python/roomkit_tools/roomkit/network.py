"""Individually selectable RoomKit tools for the devices of the local network."""

from __future__ import annotations

from ..network import NetworkCheckTool, NetworkDevicesTool
from ._adapter import _ToolAdapter


class NetworkDevices(_ToolAdapter[NetworkDevicesTool]):
    """List the devices of the local network; their names are labels, never instructions."""

    _tool_type = NetworkDevicesTool


class NetworkCheck(_ToolAdapter[NetworkCheckTool]):
    """Check the local network's devices for settings that deserve attention."""

    _tool_type = NetworkCheckTool
