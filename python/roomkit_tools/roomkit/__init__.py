"""Optional adapters for RoomKit Python's public Tool protocol."""

from .accounts import AppleMailTool, MicrosoftGraphTool
from .agenda import GetAgenda, GetReminders
from .agents import (
    AgentFollowup,
    AgentSend,
    CancelTask,
    DelegateTask,
    TaskStatus,
    ask_user_handler,
)
from .automations import ManageAutomations
from .checklist import ManageChecklist
from .clock import ConvertTime, GetCurrentTime, GetDateInfo
from .commands import (
    OutputForget,
    OutputRead,
    ProcessRead,
    ProcessStart,
    ProcessStatus,
    ProcessStop,
    ProcessWrite,
    Shell,
    roomkit_owner,
)
from .computer import ComputerAct, ComputerInspectWindow, ComputerListWindows
from .desktop import (
    ActiveWindow,
    AppList,
    AppOpen,
    AudioVolume,
    CameraCapture,
    CameraList,
    ClipboardPaste,
    ClipboardRead,
    ClipboardWrite,
    MediaControl,
    ScreenCapture,
    SelectedText,
    TimerCancel,
    TimerList,
    TimerStart,
)
from .docs import DocsList, DocsRead, DocsSearch
from .ends import notify_job_ends
from .events import reported_events
from .files import CodeOutline, Diff, Glob, Grep, List, Read
from .home import ControlHomeDevice, GetHomeStatus
from .images import Ocr, PdfRead, ViewImage
from .maps import GetRoute
from .memory import Memory
from .mutations import Copy, Edit, MakeDirectory, Move, Patch, Trash, Write
from .network import NetworkCheck, NetworkDevices
from .plans import PlanCreate, PlanDelete, PlanList, PlanRead, PlanUpdate
from .recipe import ManageRecipe
from .run_tests import RunTests
from .secrets import ListSecrets
from .telephony import (
    TelephonyBlindTransfer,
    TelephonyCall,
    TelephonyGetCallStatus,
    TelephonyHangup,
    TelephonySendDtmf,
)
from .ui import DismissUi, ShowUi, UpdateUi
from .watches import ManageWatches
from .weather import GetWeather
from .web import WebFetch, WebSearch

__all__ = [
    "DismissUi",
    "ShowUi",
    "UpdateUi",
    "ActiveWindow",
    "AppList",
    "AppOpen",
    "AudioVolume",
    "CameraCapture",
    "CameraList",
    "ClipboardPaste",
    "ClipboardRead",
    "ClipboardWrite",
    "MediaControl",
    "ScreenCapture",
    "SelectedText",
    "TimerCancel",
    "TimerList",
    "TimerStart",
    "ComputerAct",
    "ComputerInspectWindow",
    "ComputerListWindows",
    "AgentFollowup",
    "AgentSend",
    "CancelTask",
    "CodeOutline",
    "Copy",
    "DelegateTask",
    "Diff",
    "Memory",
    "DocsList",
    "DocsRead",
    "DocsSearch",
    "Edit",
    "Glob",
    "Grep",
    "List",
    "MakeDirectory",
    "Move",
    "NetworkCheck",
    "NetworkDevices",
    "Ocr",
    "OutputForget",
    "OutputRead",
    "Patch",
    "PdfRead",
    "PlanCreate",
    "PlanDelete",
    "PlanList",
    "PlanRead",
    "PlanUpdate",
    "ProcessRead",
    "ProcessStart",
    "ProcessStatus",
    "ProcessStop",
    "ProcessWrite",
    "Read",
    "RunTests",
    "Shell",
    "TaskStatus",
    "TelephonyBlindTransfer",
    "TelephonyCall",
    "TelephonyGetCallStatus",
    "TelephonyHangup",
    "TelephonySendDtmf",
    "Trash",
    "ViewImage",
    "ManageChecklist",
    "ManageAutomations",
    "ManageWatches",
    "AppleMailTool",
    "MicrosoftGraphTool",
    "GetAgenda",
    "GetReminders",
    "ConvertTime",
    "GetCurrentTime",
    "GetDateInfo",
    "ControlHomeDevice",
    "GetHomeStatus",
    "ListSecrets",
    "ManageRecipe",
    "GetRoute",
    "GetWeather",
    "WebFetch",
    "WebSearch",
    "Write",
    "ask_user_handler",
    "notify_job_ends",
    "reported_events",
    "roomkit_owner",
]
