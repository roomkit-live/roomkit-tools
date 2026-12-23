"""Every tool's input schema, as an integrator hands it to a model."""

from __future__ import annotations

import json
import unittest
from pathlib import Path

from roomkit_tools import OutputStore, ProcessSession, ShellTool, UiSession
from roomkit_tools.agenda import AgendaTool, RemindersTool
from roomkit_tools.agents import (
    AgentFollowupTool,
    AgentSendTool,
    AskUserTool,
    CancelTaskTool,
    DelegateTaskTool,
    TaskStatusTool,
)
from roomkit_tools.automations import AutomationTool
from roomkit_tools.checklist import ChecklistTool
from roomkit_tools.clock import ConvertTimeTool, CurrentTimeTool, DateInfoTool
from roomkit_tools.code import CodeOutlineTool
from roomkit_tools.computer import (
    ComputerActTool,
    ComputerInspectWindowTool,
    ComputerListWindowsTool,
)
from roomkit_tools.desktop import (
    ActiveWindowTool,
    AppListTool,
    AppOpenTool,
    AudioVolumeTool,
    CameraCaptureTool,
    CameraListTool,
    ClipboardPasteTool,
    ClipboardReadTool,
    ClipboardWriteTool,
    MediaControlTool,
    ScreenCaptureTool,
    SelectedTextTool,
    TimerCancelTool,
    TimerListTool,
    TimerStartTool,
)
from roomkit_tools.docs import DocsListTool, DocsReadTool, DocsSearchTool
from roomkit_tools.fs import (
    CopyTool,
    DiffTool,
    EditTool,
    GlobTool,
    GrepTool,
    ListTool,
    MakeDirectoryTool,
    MoveTool,
    PatchTool,
    ReadTool,
    TrashTool,
    WriteTool,
)
from roomkit_tools.home import HomeStatusTool
from roomkit_tools.home_control import HomeControlTool
from roomkit_tools.image import ViewImageTool
from roomkit_tools.maps import RouteTool
from roomkit_tools.memory import MemoryTool
from roomkit_tools.network import NetworkCheckTool, NetworkDevicesTool
from roomkit_tools.ocr import OcrTool
from roomkit_tools.pdf import PdfReadTool
from roomkit_tools.plans import (
    PlanCreateTool,
    PlanDeleteTool,
    PlanListTool,
    PlanReadTool,
    PlanUpdateTool,
)
from roomkit_tools.recipe import RecipeTool
from roomkit_tools.search import WebSearchTool
from roomkit_tools.secrets import ListSecretsTool
from roomkit_tools.telephony import (
    TelephonyBlindTransferTool,
    TelephonyCallTool,
    TelephonyGetCallStatusTool,
    TelephonyHangupTool,
    TelephonySendDtmfTool,
)
from roomkit_tools.watches import WatchTool
from roomkit_tools.weather import WeatherTool
from roomkit_tools.web import WebFetchTool

NUMBER_WIDTHS = {
    "int",
    "int8",
    "int16",
    "int32",
    "int64",
    "int128",
    "uint",
    "uint8",
    "uint16",
    "uint32",
    "uint64",
    "uint128",
    "float",
    "double",
}
ONE_SCHEMA = ("items", "additionalProperties", "not", "if", "then", "else", "contains")
SCHEMA_LISTS = ("anyOf", "oneOf", "allOf", "prefixItems")
SCHEMA_MAPS = ("properties", "patternProperties", "$defs")


def definitions() -> list[dict]:
    tools = (
        ActiveWindowTool,
        AgentFollowupTool,
        AgentSendTool,
        AppListTool,
        AppOpenTool,
        AskUserTool,
        AudioVolumeTool,
        CameraCaptureTool,
        CameraListTool,
        CancelTaskTool,
        ClipboardPasteTool,
        ClipboardReadTool,
        ClipboardWriteTool,
        CodeOutlineTool,
        ComputerActTool,
        ComputerInspectWindowTool,
        ComputerListWindowsTool,
        CopyTool,
        DelegateTaskTool,
        DiffTool,
        DocsListTool,
        DocsReadTool,
        DocsSearchTool,
        MemoryTool,
        EditTool,
        GlobTool,
        GrepTool,
        ListTool,
        MakeDirectoryTool,
        MediaControlTool,
        MoveTool,
        NetworkCheckTool,
        NetworkDevicesTool,
        OcrTool,
        PatchTool,
        PdfReadTool,
        PlanCreateTool,
        PlanDeleteTool,
        PlanListTool,
        PlanReadTool,
        PlanUpdateTool,
        ReadTool,
        ScreenCaptureTool,
        SelectedTextTool,
        ShellTool,
        TaskStatusTool,
        TelephonyBlindTransferTool,
        TelephonyCallTool,
        TelephonyGetCallStatusTool,
        TelephonyHangupTool,
        TelephonySendDtmfTool,
        TimerCancelTool,
        TimerListTool,
        TimerStartTool,
        TrashTool,
        ViewImageTool,
        ChecklistTool,
        AutomationTool,
        WatchTool,
        AgendaTool,
        RemindersTool,
        ConvertTimeTool,
        CurrentTimeTool,
        DateInfoTool,
        HomeControlTool,
        HomeStatusTool,
        ListSecretsTool,
        RecipeTool,
        RouteTool,
        WeatherTool,
        WebFetchTool,
        WebSearchTool,
        WriteTool,
    )
    named = [
        ProcessSession.definition(f"process_{name}")
        for name in ("start", "status", "read", "write", "stop")
    ]
    stored = [OutputStore.definition(f"output_{name}") for name in ("read", "forget")]
    ui = [UiSession.definition(name) for name in ("show_ui", "update_ui", "dismiss_ui")]
    return [tool.definition() for tool in tools] + named + stored + ui


def schemas_in(schema):
    """Yield `schema` and every schema it holds; property names are no keywords."""
    if not isinstance(schema, dict):
        return
    yield schema
    for keyword in ONE_SCHEMA:
        yield from schemas_in(schema.get(keyword))
    for keyword in SCHEMA_LISTS:
        for held in schema.get(keyword, ()):
            yield from schemas_in(held)
    for keyword in SCHEMA_MAPS:
        for held in schema.get(keyword, {}).values():
            yield from schemas_in(held)


class ModelSchemaTest(unittest.TestCase):
    def test_every_tool_of_the_contract_snapshot_is_checked(self):
        snapshot = Path(__file__).resolve().parent / "public_api_contracts.json"
        tools = json.loads(snapshot.read_text(encoding="utf-8"))["tools"]
        self.assertEqual(sorted(d["name"] for d in definitions()), sorted(tools))

    def test_no_schema_carries_what_only_describes_the_rust_type(self):
        for definition in definitions():
            with self.subTest(definition["name"]):
                schema = definition["input_schema"]
                for keyword in ("$schema", "title", "description"):
                    self.assertNotIn(keyword, schema)
                for held in schemas_in(schema):
                    self.assertNotIn(held.get("format"), NUMBER_WIDTHS)
                    self.assertFalse("default" in held and held["default"] is None, held)

    def test_variants_are_listed_under_any_of(self):
        # Kimi K2.7 refuses a `$ref` to a `oneOf` (through OpenCode Go, 2026-11-12).
        for definition in definitions():
            with self.subTest(definition["name"]):
                for held in schemas_in(definition["input_schema"]):
                    self.assertNotIn("oneOf", held)

    def test_a_valid_call_can_still_be_written_from_the_schema(self):
        schema = ReadTool.definition()["input_schema"]
        self.assertEqual(schema["required"], ["path"])
        self.assertIs(schema["additionalProperties"], False)
        self.assertEqual(
            schema["properties"]["offset"],
            {"type": "integer", "minimum": 1, "default": 1, "description": "First line to return."},
        )
        # An optional argument stays nullable: a model may send null for it.
        self.assertEqual(
            schema["properties"]["limit"],
            {
                "type": ["integer", "null"],
                "minimum": 1,
                "description": "Line count, capped by the host.",
            },
        )

    def test_a_property_named_like_a_keyword_is_an_argument(self):
        properties = WebFetchTool.definition()["input_schema"]["properties"]
        self.assertIn("format", properties)
        self.assertIn("title", PlanCreateTool.definition()["input_schema"]["properties"])


if __name__ == "__main__":
    unittest.main()
