"""Secret references that an agent can use without reading their values.

A model names a password with a reference such as `secret://portal/password`. The
host decides where each one can be used, asks the person, then reads the value and
delivers it itself. No tool returns a value.
"""

from __future__ import annotations

import json
from collections.abc import Mapping, Sequence
from dataclasses import asdict, dataclass
from typing import Any, NoReturn, Protocol, Self

from . import _native


class SecretValue:
    """A value that must not be shown. It cannot be printed or pickled. Python can
    keep copies in memory: keep the value short-lived."""

    __slots__ = ("_value",)

    def __init__(self, value: str) -> None:
        self._value = value

    def expose(self) -> str:
        """The text itself, for the code that delivers it. Never log it or return
        it from a tool."""
        return self._value

    def __repr__(self) -> str:
        return "SecretValue(hidden)"

    def __reduce__(self) -> NoReturn:
        raise TypeError("A secret value cannot be copied or saved")


@dataclass(frozen=True)
class SecretEntry:
    """A secret that the person set up, without its value. Safe to write in a
    configuration file. Without an application, it cannot be used yet."""

    alias: str
    backend: str
    locator: str
    fields: Sequence[str]
    applications: Sequence[str]
    label: str | None = None

    def title(self) -> str:
        """The name to show to the person: the label, or else the alias."""
        return self.alias if self.label is None else self.label

    def references(self) -> list[str]:
        """The references that a model can use, one for each field."""
        return [f"secret://{self.alias}/{field}" for field in self.fields]


class SecretBackend(Protocol):
    """A store of values, chosen by the host. Its errors can reach the model and a
    journal: never put a value, a locator or the output of another program in one."""

    def name(self) -> str:
        """The name that `SecretEntry.backend` refers to."""
        ...

    def check(self, locator: str) -> None:
        """Refuse a locator that this store cannot hold, without opening it."""
        ...

    async def read(self, locator: str, field: str) -> SecretValue:
        """Read one field. It can wait for the person to unlock the store."""
        ...


class _NativeStore:
    """A store of the Rust crate."""

    def __init__(self, store: _native._SecretStore) -> None:
        self._store = store

    def name(self) -> str:
        return self._store.name()

    def check(self, locator: str) -> None:
        """Refuse a locator that this store cannot hold, without opening it."""
        self._store.check(locator)

    async def read(self, locator: str, field: str) -> SecretValue:
        """Read one field. It can wait for the person to unlock the store."""
        token = _native._Cancellation()
        try:
            return SecretValue(await self._store.read(locator, field, token))
        finally:
            token.cancel()


class KeychainBackend(_NativeStore):
    """Values in the macOS Keychain, the Windows Credential Manager or the Secret
    Service. An entry's locator is the account name inside `service`, and holds all
    the fields of that entry."""

    def __init__(self, service: str) -> None:
        super().__init__(_native._SecretStore.keychain(service))

    async def store(self, locator: str, values: Mapping[str, SecretValue]) -> None:
        """Save every field of an entry, in place of what the locator held. For the
        host's settings, never for a model."""
        exposed = {field: value.expose() for field, value in values.items()}
        await self._store.store(locator, exposed)

    async def remove(self, locator: str) -> None:
        """Forget the entry's values. One that does not exist is no failure."""
        await self._store.remove(locator)


class OnePasswordBackend(_NativeStore):
    """Read items of 1Password through the `op` program that the person installed. An
    entry's locator is `op://vault/item`. Use one backend for each account, each with
    its name. Give an absolute program path to an application that the desktop starts.
    `timeout` is the time in seconds that the person has to unlock 1Password."""

    def __init__(
        self,
        *,
        name: str = "1password",
        program: str = "op",
        account: str | None = None,
        timeout: float = 60.0,
    ) -> None:
        super().__init__(_native._SecretStore.one_password(name, program, account, timeout))


class SecretVault:
    """The secrets of one host, and where each one can be used. It does not change:
    build another one when the person edits their secrets."""

    def __init__(self, entries: Sequence[SecretEntry], backends: Sequence[SecretBackend]) -> None:
        self._entries = tuple(entries)
        self._backends = {backend.name(): backend for backend in backends}
        encoded = json.dumps([asdict(entry) for entry in self._entries])
        self._checks = _native._SecretVault(encoded, [backend.name() for backend in backends])
        for entry in self._entries:
            self._backends[entry.backend].check(entry.locator)

    def entries(self) -> Sequence[SecretEntry]:
        """Every secret, usable or not."""
        return self._entries

    def check_fill(self, reference: str, application: str) -> SecretEntry:
        """The secret behind a reference, if it can be filled in this application.
        Reads no value: ask the person next, then call `read_for_fill`."""
        return self._entries[self._checks.check_fill(reference, application)]

    async def read_for_fill(self, reference: str, application: str) -> SecretValue:
        """Check the application again, then read the value."""
        entry = self.check_fill(reference, application)
        field = reference.removeprefix(f"secret://{entry.alias}/")
        value = await self._backends[entry.backend].read(entry.locator, field)
        _native._SecretVault.check_value(value.expose())
        return value


class ListSecretsTool:
    """Tell a model which secrets it can name. Never reads a value."""

    def __init__(self, vault: SecretVault) -> None:
        self._vault = vault

    @classmethod
    async def create(cls, vault: SecretVault) -> Self:
        return cls(vault)

    @staticmethod
    def definition() -> dict[str, Any]:
        definition: dict[str, Any] = json.loads(_native._SecretVault.definition_json())
        return definition

    async def call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        encoded = json.dumps(arguments, allow_nan=False)
        result: dict[str, Any] = json.loads(self._vault._checks.list_secrets(encoded))
        return result

    async def list_secrets(self) -> dict[str, Any]:
        """List the references, without any value."""
        return await self.call({})
