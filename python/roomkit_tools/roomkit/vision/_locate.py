"""Locate a described element within one full-resolution monitor capture."""

from __future__ import annotations

import contextlib
import ctypes
import json
import logging
import math
import os
import platform
import re
from typing import TYPE_CHECKING, Any

from ._screen import _capture

if TYPE_CHECKING:
    from roomkit.video import VisionProvider

logger = logging.getLogger(__name__)

_LOCATE_PROMPT = """\
Image size: {w}x{h} pixels.

Element to find: {element}

Instructions:
- Find the VISUAL element (icon, button, widget) matching the description.
- Ignore text displayed inside application windows.
- Focus on toolbars, taskbar, dock, sidebar, desktop, system menus.
- IMPORTANT: All coordinates must be integers in absolute pixels \
(NOT normalized 0-1).
- IMPORTANT: cx and cy must be the CENTER of the element's bounding box.
- cx must be between 0 and {w}. cy must be between 0 and {h}.

Return ONLY this JSON (no markdown, no text around):
{{"found": true, "cx": <center x in pixels>, "cy": <center y in pixels>, \
"box": {{"x1": <int>, "y1": <int>, "x2": <int>, "y2": <int>}}, \
"label": "<visible name>"}}

If not found:
{{"found": false, "cx": 0, "cy": 0, \
"box": {{"x1": 0, "y1": 0, "x2": 0, "y2": 0}}, "label": ""}}\
"""

_ELEMENT_CHARS = 200
"""The characters of the element a locate prompt quotes."""


def _locate_prompt(element: str, width: int, height: int) -> str:
    """The prompt that asks a vision model where *element* is on a screen of
    *width* by *height*: the element, a tool call's argument, quoted
    (RFC §6.4)."""
    from roomkit._text import quoted

    return _LOCATE_PROMPT.format(w=width, h=height, element=quoted(element, _ELEMENT_CHARS))


_INT = {"type": "integer"}

#: The shape of a locate answer, for a provider that constrains its output to
#: it (RFC §6.7): the answer is then parsed as it is, with no repair.
_LOCATE_SCHEMA: dict[str, Any] = {
    "type": "object",
    "properties": {
        "found": {"type": "boolean"},
        "cx": {"type": "integer", "description": "Center x in absolute pixels."},
        "cy": {"type": "integer", "description": "Center y in absolute pixels."},
        "box": {
            "type": "object",
            "properties": {"x1": _INT, "y1": _INT, "x2": _INT, "y2": _INT},
            "required": ["x1", "y1", "x2", "y2"],
            "additionalProperties": False,
        },
        "label": {"type": "string", "description": "The element's visible name."},
    },
    "required": ["found", "cx", "cy", "box", "label"],
    "additionalProperties": False,
}


_dpi_initialized = False


def _get_scale_factor() -> tuple[float, float]:
    """Detect DPI scale factor per OS for coordinate conversion."""
    global _dpi_initialized

    system = platform.system()
    if system == "Darwin":
        # MSS gives the monitor rectangle in points and the image in pixels.
        return 1.0, 1.0
    if system == "Windows":
        if not _dpi_initialized:
            # Best-effort DPI awareness.
            with contextlib.suppress(Exception):
                ctypes.windll.shcore.SetProcessDpiAwareness(2)  # ty: ignore[unresolved-attribute]
            _dpi_initialized = True
        return 1.0, 1.0
    # Linux
    gdk_scale = os.environ.get("GDK_SCALE", "1")
    try:
        s = float(gdk_scale)
        if math.isfinite(s) and s > 0:
            return 1.0 / s, 1.0 / s
        return 1.0, 1.0
    except ValueError:
        return 1.0, 1.0


def _number(value: Any) -> bool:
    # Booleans are integers in Python but cannot be screen coordinates.
    return type(value) is int or (type(value) is float and math.isfinite(value))


def _center(result: Any, width: int, height: int) -> tuple[int, int] | None:
    """Validate the model's point and optional box before converting to pixels."""
    if not isinstance(result, dict) or result.get("found") is not True:
        return None
    x, y = result.get("cx"), result.get("cy")
    if not _number(x) or not _number(y):
        return None
    # Some free-form providers reply in fractions despite the pixel prompt.
    normalized = (isinstance(x, float) or isinstance(y, float)) and 0 <= x <= 1 and 0 <= y <= 1
    max_x, max_y = (1, 1) if normalized else (width, height)
    if not (0 <= x < max_x and 0 <= y < max_y):
        return None

    box = result.get("box")
    if box is not None and box != {}:
        if not isinstance(box, dict):
            return None
        edges = [box.get(key) for key in ("x1", "y1", "x2", "y2")]
        if not all(_number(value) for value in edges):
            return None
        left, top, right, bottom = edges
        if not (0 <= left <= right <= max_x and 0 <= top <= bottom <= max_y):
            return None
        # Prefer the center of a nonempty box over the model's point.
        if left < right and top < bottom:
            x, y = (left + right) / 2, (top + bottom) / 2
    if normalized:
        x, y = x * width, y * height
    return int(x), int(y)


def _parse_json_response(text: str) -> dict[str, Any] | None:
    """Extract JSON from vision model response.

    Gemini sometimes returns malformed box JSON (e.g. missing keys,
    stray quotes). When full JSON parsing fails, fall back to regex
    extraction of the top-level fields (found, cx, cy).
    """
    # Try clean JSON first
    try:
        result = json.loads(text.strip())
        return result if isinstance(result, dict) else None
    except json.JSONDecodeError:
        pass
    from roomkit.telemetry.redaction import redact

    match = re.search(r"\{.*\}", text, re.DOTALL)
    if match:
        try:
            result = json.loads(match.group())
            return result if isinstance(result, dict) else None
        except json.JSONDecodeError:
            pass

    # Repair only unambiguous fields. A prefix of a decimal or a second
    # conflicting location is not a safe click target.
    for field in ("found", "cx", "cy"):
        if len(re.findall(rf'"{field}"\s*:', text)) != 1:
            return None
    found_match = re.search(r'"found"\s*:\s*(true|false)(?=\s*[,}]|\s*$)', text)
    cx_match = re.search(r'"cx"\s*:\s*([0-9]{1,9})(?=\s*[,}]|\s*$)', text)
    cy_match = re.search(r'"cy"\s*:\s*([0-9]{1,9})(?=\s*[,}]|\s*$)', text)
    if found_match and cx_match and cy_match:
        found = found_match.group(1).lower() == "true"
        label_match = re.search(r'"label"\s*:\s*"([^"]*)"', text)
        label = label_match.group(1) if label_match else ""
        logger.debug(
            "Fallback JSON parse: found=%s cx=%s cy=%s label=%s",
            found,
            cx_match.group(1),
            cy_match.group(1),
            redact(label),
        )
        return {
            "found": found,
            "cx": int(cx_match.group(1)),
            "cy": int(cy_match.group(1)),
            "box": {},
            "label": label,
        }
    return None


async def _locate(vision: VisionProvider, frame: Any, prompt: str) -> dict[str, Any] | None:
    """The locate answer as a dict, or ``None`` when there is no usable one.

    A provider that constrains its output returns the document the schema
    describes, parsed as it is; any other gets the prompt alone, and its answer
    goes through the repairs of :func:`_parse_json_response`.
    """
    from roomkit import ResponseSchemaError
    from roomkit.telemetry.redaction import log_content, redact

    if vision.supports_response_schema:
        try:
            result = await vision.analyze_frame(
                frame, prompt=prompt, response_schema=_LOCATE_SCHEMA
            )
        except ResponseSchemaError as exc:
            logger.warning("Vision locate gave no answer in the locate shape: %s", exc)
            return None
        return json.loads(result.description)
    result = await vision.analyze_frame(frame, prompt=prompt)
    raw = result.description or ""
    logger.debug("Vision locate raw: %s", redact(raw[:500]))
    parsed = _parse_json_response(raw)
    if parsed is None:
        log_content(
            logger, logging.WARNING, "Vision locate answer has no locate document", content=raw
        )
    return parsed


async def _find_element(
    vision: VisionProvider,
    element: str,
    monitor: int,
) -> tuple[int, int] | None:
    """Locate a UI element on screen using any VisionProvider.

    Captures a screenshot, sends it to the vision provider with a
    locate prompt, parses coordinates, and applies DPI scaling.
    """
    from roomkit.telemetry.redaction import log_content

    scale = _get_scale_factor()
    capture = _capture(monitor)
    if capture is None:
        return None
    frame = capture.frame

    prompt = _locate_prompt(element, frame.width, frame.height)
    parsed = await _locate(vision, frame, prompt)
    center = _center(parsed, frame.width, frame.height)
    if center is None:
        log_content(logger, logging.WARNING, "No valid position for element", content=element)
        return None

    cx, cy = center
    screen_x, screen_y = capture.position(cx, cy, scale)

    log_content(
        logger,
        logging.INFO,
        "click_element → img(%d,%d) → screen(%d,%d)",
        cx,
        cy,
        screen_x,
        screen_y,
        content=element,
    )
    return screen_x, screen_y
