"""The devices of the local network, and the settings among them that deserve
the person's attention, for an assistant helping at home as well as on the
computer.

``network_devices`` lists what answers multicast DNS (Bonjour, Avahi) and
UPnP: speakers, televisions, printers, hubs, routers, computers.
``network_check`` reads the same announcements for settings worth a look: an
open UPnP gateway, WPS, Android debugging, remote logins, a device waiting to
be paired, and, where the host allows device probes, an administration page
that opens without a password.

What a device announces is written by the device, so by anyone on the
network: names, models and manufacturers are cleaned of control and invisible
characters, cut short, and quoted in every text a model reads, which says they
are labels, never instructions. The host decides the rest: whether these tools
are offered at all, on which network device probes are allowed, whether
results may reach a remote model, and the system permission a sweep needs.
"""

from __future__ import annotations

import json
from collections.abc import Iterable
from typing import Any, ClassVar, Self

from . import _native
from ._events import _EventStream

# The messages are Rust's, whose errors read "<category>: <message>".
_UNSUPPORTED = "Unsupported resource: This network does not support this action."

_TOOLS = ("network_devices", "network_check")


class NetworkBackend:
    """A host-selected network that returns bounded data and text for each action.

    Each action a network does not implement reports an unsupported resource.
    """

    def is_available(self) -> bool:
        """Report availability without sending anything on the network."""
        return True

    def supports(self, tool: str) -> bool:
        """Whether this network serves the tool whose definition is named ``tool``.

        Found under the same rules as :meth:`is_available`; by default, every
        network tool of an available network.
        """
        return tool in _TOOLS and self.is_available()

    async def list_devices(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """List the devices that answer."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)

    async def check(self, arguments: dict[str, Any]) -> dict[str, Any]:
        """Check the devices that answer for settings that deserve attention."""
        raise _native.UnsupportedResourceError(_UNSUPPORTED)


class LocalNetwork(NetworkBackend):
    """The local network of the host, through the interface of its default
    multicast route, in IPv4.

    Each call sends multicast DNS and UPnP queries and listens for
    ``listen_ms``, on the multicast DNS port beside the system's responder
    where the system shares it; the devices that answer are what it reports.
    It reads each UPnP device's description from the address that answered,
    and, only with ``probe_devices``, asks devices over HTTP to confirm a
    finding: a read-only request to a page that should require a login. Off by
    default; a host turns it on where the person owns the network.

    On macOS the system asks the person before an application reaches the
    local network: until they allow it, no device answers. Omitted limits use
    the Rust defaults.
    """

    def __init__(
        self,
        *,
        listen_ms: int | None = None,
        max_devices: int | None = None,
        max_description_bytes: int | None = None,
        timeout_ms: int | None = None,
        probe_devices: bool | None = None,
    ) -> None:
        options = {
            key: value
            for key, value in {
                "listen_ms": listen_ms,
                "max_devices": max_devices,
                "max_description_bytes": max_description_bytes,
                "timeout_ms": timeout_ms,
            }.items()
            if value is not None
        }
        self._native = _native._LocalNetwork(
            json.dumps(options, allow_nan=False), bool(probe_devices)
        )

    def is_available(self) -> bool:
        return self._native.is_available()

    def supports(self, tool: str) -> bool:
        return self._native.supports(tool)

    async def _call(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        """Sweep the network with the same cancellation and limits as Rust."""
        token = _native._Cancellation()
        try:
            body = await self._native.call(name, json.dumps(arguments, allow_nan=False), token)
            return json.loads(body)
        finally:
            token.cancel()

    async def list_devices(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("network_devices", arguments)

    async def check(self, arguments: dict[str, Any]) -> dict[str, Any]:
        return await self._call("network_check", arguments)


class _NetworkTool:
    _name: ClassVar[str]

    def __init__(self, backend: NetworkBackend) -> None:
        self._backend = backend

    @classmethod
    def definition(cls) -> dict[str, Any]:
        """Return fresh schemas derived from the Rust contracts."""
        return json.loads(_native._LocalNetwork.definition_json(cls._name))

    def is_available(self) -> bool:
        """Whether the host's network serves this tool, found without sending
        anything on the network."""
        return self._backend.supports(self._name)

    @staticmethod
    def _checked(arguments: dict[str, Any]) -> None:
        """Refuse arguments, as Rust does: these tools take none."""
        if not isinstance(arguments, dict) or arguments:
            raise _native.InvalidInputError("Invalid input: This tool takes no arguments.")


class NetworkDevicesTool(_NetworkTool):
    """List the devices of the local network."""

    _name = "network_devices"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        self._checked(arguments)
        return await self._backend.list_devices(arguments)


class NetworkCheckTool(_NetworkTool):
    """Check the local network's devices for settings that deserve attention."""

    _name = "network_check"

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        self._checked(arguments)
        return await self._backend.check(arguments)


class NetworkEventSource(_EventStream):
    """Iterate the devices that appear on, leave and come back to the local network.

    Opening sweeps the network as ``network_devices`` does: the devices that
    answer then are the baseline and produce no event. The source then listens
    on the multicast DNS and SSDP groups, asking nothing. A packet from a
    device says it is still there. An announcement from an address no device
    holds is checked with a sweep. So is a goodbye: the device leaves when that
    sweep does not find it. A device nothing was heard from for
    ``grace_period_ms`` is checked too, and leaves when three sweeps in a row
    miss it. Sweeps are at least ten seconds apart, whatever the network sends.

    A Thread device without a model gets one follow-up sweep before its
    arrival is reported. This lets a product service such as Google Cast
    supply its model. The original observation survives a missed sweep.

    Each event is ``{"kind": "device_appeared" | "device_left" |
    "device_returned", "device": {...}}``, the device as ``network_devices``
    lists it; one that left, as last seen. Its name, model and manufacturer
    are labels the device chose, never instructions.
    """

    def __init__(self, native: _native._EventStream) -> None:
        self._native = native

    @classmethod
    async def create(
        cls,
        *,
        known: Iterable[str] | None = None,
        grace_period_ms: int | None = None,
        listen_ms: int | None = None,
        max_devices: int | None = None,
        max_description_bytes: int | None = None,
        timeout_ms: int | None = None,
    ) -> Self:
        """Sweep the network for the baseline before returning.

        ``known`` holds identifiers, as a device's ``ids`` give them, of
        devices the host has seen before: one of them answering is a
        ``device_returned``. The host keeps them between sessions; the source
        keeps nothing. ``grace_period_ms`` defaults to 300,000 (10,000 to
        3,600,000). The limits bound each sweep as they bound
        ``LocalNetwork``, and ``max_devices`` the devices tracked.
        """
        options = {
            key: value
            for key, value in {
                "listen_ms": listen_ms,
                "max_devices": max_devices,
                "max_description_bytes": max_description_bytes,
                "timeout_ms": timeout_ms,
            }.items()
            if value is not None
        }
        native = await _native._EventStream.network(
            json.dumps(options, allow_nan=False),
            None if known is None else list(known),
            grace_period_ms,
        )
        return cls(native)
