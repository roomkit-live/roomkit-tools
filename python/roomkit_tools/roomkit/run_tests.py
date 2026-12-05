"""A test executable and its real exit status, with bounded logs for the model."""

from __future__ import annotations

from time import monotonic_ns
from typing import Any

from .._native import InvalidInputError
from .._shell import ShellTool
from ._adapter import _ToolAdapter
from .commands import _roomkit_owner


class RunTests(_ToolAdapter[ShellTool]):
    """Run tests using the host's configured shell, process limits and archives."""

    _tool_type = ShellTool

    @property
    def definition(self) -> dict[str, Any]:
        """Declare literal arguments and the optional working directory and timeout."""
        return {
            "name": "run_tests",
            "description": (
                "Run a test executable with literal arguments. Returns its verdict, exit status, "
                "duration and the last 15 lines of each stream. Pass the runner directly, "
                "e.g. program=npx, args=[vitest,run]."
            ),
            "parameters": {
                "type": "object",
                "additionalProperties": False,
                "required": ["program"],
                "properties": {
                    "program": {"type": "string", "minLength": 1},
                    "args": {"type": "array", "items": {"type": "string"}},
                    "cwd": {
                        "type": "string",
                        "description": "Workspace-relative working directory.",
                    },
                    "timeout_ms": {"type": "integer", "minimum": 1},
                },
            },
        }

    async def _call(self, arguments: dict[str, Any]) -> dict[str, Any]:
        if arguments.keys() - {"program", "args", "cwd", "timeout_ms"}:
            raise InvalidInputError("Unknown test runner argument")
        program = arguments.get("program")
        args = arguments.get("args", [])
        if not isinstance(program, str) or not program or program.startswith("-"):
            raise InvalidInputError("Expected a test executable name or path")
        if not isinstance(args, list) or not all(isinstance(word, str) for word in args):
            raise InvalidInputError("Expected an array of literal arguments")
        command = "exec " + " ".join(
            "'" + word.replace("'", "'\\''") + "'" for word in [program, *args]
        )
        owner = _roomkit_owner("test runner")
        start = monotonic_ns()
        result = await self._tool._call(
            {
                "command": command,
                "cwd": arguments.get("cwd"),
                "timeout_ms": arguments.get("timeout_ms"),
            },
            owner,
        )
        data = result["data"]
        elapsed = (monotonic_ns() - start) // 1_000_000
        if data.get("process_id") is not None:
            verdict = "running"
        elif data["timed_out"]:
            verdict = "timed_out"
        elif data["exit_code"] == 0:
            verdict = "passed"
        else:
            verdict = "failed"
        data.update(verdict=verdict, duration_ms=elapsed)
        code = data["exit_code"] if data["exit_code"] is not None else "null"
        header = f"verdict={verdict} exit_code={code} duration_ms={elapsed}"
        for field in ("signal", "process_id"):
            if data.get(field) is not None:
                header += f" {field}={data[field]}"
        if not data["output_complete"]:
            header += " output_complete=false"
        lines = [header]
        for label in ("stdout", "stderr"):
            archive = data[label].get("archive") or {}
            if archive.get("archive_id") is not None:
                lines.append(f"{label}.archive_id={archive['archive_id']}")
        for label in ("stdout", "stderr"):
            stream = data[label]
            text = stream["text"]
            if text:
                trailing = text.endswith("\n")
                records = text.removesuffix("\n").rsplit("\n", 15)
                suffix = " (tail)" if stream["truncated"] or len(records) > 15 else ""
                tail = "\n".join(records[-15:]) + ("\n" if trailing else "")
                lines.append(f"{label}{suffix}:\n{tail}")
        result["text"] = "\n".join(lines)
        return result
