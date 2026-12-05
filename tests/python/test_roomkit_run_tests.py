"""Test runner verdicts and output under the calling agent's identity."""

import tempfile
import unittest

from roomkit.core.exceptions import ToolRefusedError
from roomkit_helpers import in_call, served
from roomkit_tools import RunTests, ShellTool


class RunTestsTests(unittest.IsolatedAsyncioTestCase):
    async def test_exit_status_literal_arguments_and_output_tail(self):
        with tempfile.TemporaryDirectory() as directory:
            shell = await ShellTool.create(directory)
            self.addAsyncCleanup(shell.close)
            runner = RunTests(shell)
            args = {
                "program": "sh",
                "args": [
                    "-c",
                    'for i in $(seq 30); do echo line-$i; done; echo "$1" >&2; exit 9',
                    "runner",
                    "a ' quote | tail",
                ],
            }
            with self.assertRaises(ToolRefusedError):
                await runner.handler("run_tests", args)
            with in_call("room", "agent"):
                text, data = await served(runner.handler, "run_tests", args)
                self.assertEqual((data["verdict"], data["exit_code"]), ("failed", 9))
                self.assertIn("line-16\n", text)
                self.assertNotIn("line-15\n", text)
                self.assertIn("a ' quote | tail", text)
                _, green = await served(runner.handler, "run_tests", {"program": "true"})
                self.assertEqual(green["verdict"], "passed")
                _, timeout = await served(
                    runner.handler,
                    "run_tests",
                    {"program": "sleep", "args": ["2"], "timeout_ms": 30},
                )
                self.assertEqual(timeout["verdict"], "timed_out")
