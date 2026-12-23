"""A model names a secret and never gets its value. No real store is opened."""

import asyncio
import pickle
import stat
import sys
import tempfile
import unittest
from pathlib import Path

from roomkit_tools import (
    AccessRefusedError,
    InvalidInputError,
    ListSecrets,
    ListSecretsTool,
    ToolError,
    UnsupportedResourceError,
)
from roomkit_tools.secrets import (
    KeychainBackend,
    OnePasswordBackend,
    SecretEntry,
    SecretValue,
    SecretVault,
)

VALUE = "correct horse battery staple"


class Memory:
    def __init__(self, value=VALUE):
        self.reads = []
        self.value = value

    def name(self):
        return "memory"

    def check(self, locator):
        if not locator.startswith("item-"):
            raise InvalidInputError("Unknown item.")

    async def read(self, locator, field):
        self.reads.append((locator, field))
        return SecretValue(self.value)


def portal(**changes):
    entry = {
        "alias": "portal",
        "backend": "memory",
        "locator": "item-1",
        "fields": ["password"],
        "label": "Client portal",
        "applications": ["Browser"],
    }
    return SecretEntry(**{**entry, **changes})


def made_up_op(folder):
    program = Path(folder, "op")
    program.write_text(
        "#!/bin/sh\n"
        'case "$*" in\n'
        f"  *op://Private/Portal/password*) printf '%s' '{VALUE}' ;;\n"
        "  *op://Private/Slow/*) sleep 30 ;;\n"
        f"  *) echo '{VALUE}' >&2; exit 1 ;;\n"
        "esac\n"
    )
    program.chmod(stat.S_IRWXU)
    return program


class SecretTests(unittest.IsolatedAsyncioTestCase):
    async def test_a_value_is_read_only_for_an_allowed_application(self):
        store = Memory()
        locked = SecretEntry("bank", "memory", "item-2", ["password"], [])
        vault = SecretVault([locked, portal()], [store])
        for reference, application in [
            ("secret://portal/password", "browser"),
            ("secret://portal/password", ""),
            ("secret://bank/password", "Browser"),
        ]:
            with self.assertRaises(AccessRefusedError):
                await vault.read_for_fill(reference, application)
        for reference in ["secret://portal/pin", "secret://other/password", "portal", VALUE]:
            with self.assertRaises(InvalidInputError) as refused:
                await vault.read_for_fill(reference, "Browser")
            self.assertNotIn(VALUE, str(refused.exception))
        self.assertEqual(store.reads, [])
        entry = vault.check_fill("secret://portal/password", "Browser")
        self.assertEqual((entry.title(), store.reads), ("Client portal", []))
        value = await vault.read_for_fill("secret://portal/password", "Browser")
        self.assertEqual(value.expose(), VALUE)
        self.assertEqual(store.reads, [("item-1", "password")])

    async def test_the_model_reads_names_only(self):
        tool = await ListSecretsTool.create(SecretVault([portal()], [Memory()]))
        result = await tool.list_secrets()
        self.assertEqual(
            result["data"]["secrets"],
            [
                {
                    "title": "Client portal",
                    "references": ["secret://portal/password"],
                    "applications": ["Browser"],
                }
            ],
        )
        self.assertNotIn("item-1", str(result))
        self.assertEqual(ListSecrets(tool).definition["name"], "list_secrets")
        with self.assertRaises(InvalidInputError):
            await tool.call({"alias": "portal"})

    async def test_a_value_does_not_show_itself(self):
        value = SecretValue(VALUE)
        self.assertNotIn(VALUE, f"{value} {value!r}")
        with self.assertRaises(TypeError):
            pickle.dumps(value)
        for wrong in ["", "x" * (64 * 1024 + 1)]:
            vault = SecretVault([portal()], [Memory(wrong)])
            with self.assertRaises(UnsupportedResourceError):
                await vault.read_for_fill("secret://portal/password", "Browser")

    async def test_a_wrong_configuration_is_refused_before_any_use(self):
        store = Memory()
        for entries in [
            [portal(), portal()],
            [portal(alias="a b")],
            [portal(fields=[])],
            [portal(backend="missing")],
            [portal(locator="elsewhere")],
        ]:
            with self.assertRaises(InvalidInputError):
                SecretVault(entries, [store])
        with self.assertRaises(InvalidInputError):
            SecretVault([], [store, store])
        with self.assertRaises(InvalidInputError):
            KeychainBackend("live.roomkit.tools.test").check("a/b")
        with self.assertRaises(ToolError):
            OnePasswordBackend(timeout=0)

    @unittest.skipIf(sys.platform == "win32", "the made-up program is a shell script")
    async def test_one_password_reads_one_reference(self):
        with tempfile.TemporaryDirectory() as folder:
            program = made_up_op(folder)
            store = OnePasswordBackend(program=str(program))
            self.assertEqual(store.name(), "1password")
            value = await store.read("op://Private/Portal", "password")
            self.assertEqual(value.expose(), VALUE)
            with self.assertRaises(ToolError) as failed:
                await store.read("op://Private/Other", "password")
            self.assertNotIn(VALUE, str(failed.exception))
            waiting = asyncio.create_task(store.read("op://Private/Slow", "password"))
            await asyncio.sleep(0.2)
            waiting.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await waiting


if __name__ == "__main__":
    unittest.main()
