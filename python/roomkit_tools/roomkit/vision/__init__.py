"""One-shot visual questions and opt-in desktop control for RoomKit.

The host owns the vision client. Only the answer to the visual question
is returned to the conversation. Importing these tools opens no devices.
"""

from ._input import ScreenInputTools
from ._screen import DescribeScreenTool, capture_screen_frame
from ._webcam import (
    DescribeWebcamTool,
    ListWebcamsTool,
    WebcamInfo,
    capture_webcam_frame,
    list_webcams,
    save_frame,
)

__all__ = [
    "DescribeScreenTool",
    "DescribeWebcamTool",
    "ListWebcamsTool",
    "ScreenInputTools",
    "WebcamInfo",
    "capture_screen_frame",
    "capture_webcam_frame",
    "list_webcams",
    "save_frame",
]
