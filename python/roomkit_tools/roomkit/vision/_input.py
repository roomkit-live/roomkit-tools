"""Keyboard and mouse control tools for AI screen assistants.

Lets an AI agent type text, press keys, and click on UI elements
described in natural language. Mouse clicks use a VisionProvider to
locate the element precisely (DPI-aware).

Requires ``pyautogui`` and ``mss``::

    pip install roomkit[screen-input,screen-capture]

Example::

    from roomkit_tools.roomkit.vision import ScreenInputTools
    from roomkit_providers.vision.gemini import GeminiVision, GeminiVisionConfig

    vision = GeminiVision(GeminiVisionConfig(api_key="..."))
    input_tools = ScreenInputTools(vision=vision)

    voice = RealtimeVoiceChannel(
        "voice",
        tools=[*input_tools.definitions],
        tool_handler=input_tools.handler,
    )
"""

from __future__ import annotations

import json
import logging
import platform
import subprocess  # nosec B404
import sys
from typing import TYPE_CHECKING, Any

from ._locate import _find_element

if TYPE_CHECKING:
    from roomkit.video import VisionProvider

logger = logging.getLogger(__name__)

# ---------------------------------------------------------------------------
# Tool definitions
# ---------------------------------------------------------------------------

TYPE_TEXT_TOOL: dict[str, Any] = {
    "name": "type_text",
    "description": (
        "Type text using the keyboard into the currently focused field. "
        "Make sure the right field has focus first (use press_key with "
        "'ctrl+l' for browser address bar, 'tab' to move between fields)."
    ),
    "parameters": {
        "type": "object",
        "properties": {
            "text": {
                "type": "string",
                "description": "The text to type.",
            },
        },
        "required": ["text"],
    },
}


def _press_key_description() -> str:
    """Build OS-aware press_key tool description."""
    base = (
        "Press a keyboard key or key combination. "
        "Special keys: enter, tab, escape, backspace, delete, space, "
        "up, down, left, right, home, end, f1-f12, ctrl, alt, shift, command. "
        "Combos use + separator."
    )
    if platform.system() == "Darwin":
        return (
            f"{base} "
            "IMPORTANT: On macOS, use 'command' (NOT 'ctrl') for standard shortcuts. "
            "Examples: 'command+t' (new tab), 'command+l' (address bar), "
            "'command+c' (copy), 'command+v' (paste), 'command+space' (Spotlight)."
        )
    return (
        f"{base} "
        "Examples: 'ctrl+t' (new tab), 'ctrl+l' (address bar), "
        "'ctrl+c' (copy), 'ctrl+v' (paste), 'alt+tab' (switch window)."
    )


def _press_key_param_description() -> str:
    """Build OS-aware key parameter description."""
    if platform.system() == "Darwin":
        return (
            "Key name or combo. macOS examples: 'enter', 'tab', "
            "'command+t', 'command+l', 'command+c', 'command+space'."
        )
    return (
        "Key name or combo. Examples: 'enter', 'tab', "
        "'ctrl+a', 'ctrl+c', 'ctrl+v', 'alt+tab', 'ctrl+l'."
    )


def _build_press_key_tool() -> dict[str, Any]:
    """Build the press_key tool definition lazily (OS-aware descriptions)."""
    return {
        "name": "press_key",
        "description": _press_key_description(),
        "parameters": {
            "type": "object",
            "properties": {
                "key": {
                    "type": "string",
                    "description": _press_key_param_description(),
                },
            },
            "required": ["key"],
        },
    }


SCROLL_TOOL: dict[str, Any] = {
    "name": "scroll",
    "description": (
        "Scroll the mouse wheel at the current position. "
        "Positive clicks scroll up, negative scroll down."
    ),
    "parameters": {
        "type": "object",
        "properties": {
            "clicks": {
                "type": "integer",
                "description": "Scroll amount (positive=up, negative=down).",
            },
        },
        "required": ["clicks"],
    },
}

CLICK_ELEMENT_TOOL: dict[str, Any] = {
    "name": "click_element",
    "description": (
        "Click on a UI element described in natural language. "
        "The tool captures the screen, uses vision AI to find the "
        "element's exact position, and clicks on it. "
        "Describe the element precisely: its label, icon, location."
    ),
    "parameters": {
        "type": "object",
        "properties": {
            "element": {
                "type": "string",
                "description": (
                    "Precise description of the UI element to click. "
                    "Examples: 'the Chrome icon in the taskbar', "
                    "'the address bar in the browser', "
                    "'the Search button', 'the first search result link'"
                ),
            },
            "button": {
                "type": "string",
                "enum": ["left", "right"],
                "description": "Mouse button (default: left).",
            },
            "double": {
                "type": "boolean",
                "description": "Double-click if true (default: false).",
            },
        },
        "required": ["element"],
    },
}

# ---------------------------------------------------------------------------
# pyautogui wrapper
# ---------------------------------------------------------------------------

_FAILSAFE_ERROR = (
    "Stopped by the user: the mouse was moved to a screen corner (pyautogui "
    "failsafe), so nothing was typed or clicked. Do not retry until the user "
    "asks you to continue."
)


def _get_pyautogui() -> Any:
    """Lazy-import pyautogui.

    Its failsafe is left as the host set it, on by default: a person who
    moves the mouse to a screen corner makes every following call raise
    ``FailSafeException``. That is the only emergency stop a person has
    over a mouse and keyboard driven by a model, so the library never
    turns it off; a host that wants it off sets ``pyautogui.FAILSAFE``
    itself.
    """
    try:
        import pyautogui

        return pyautogui
    except ImportError:
        raise ImportError("pyautogui is required — pip install roomkit[screen-input]") from None


def _is_failsafe(exc: BaseException) -> bool:
    """Whether *exc* is pyautogui's failsafe: the mouse sits in a screen corner.

    pyautogui is necessarily imported once it raised, so the class is read
    from ``sys.modules`` rather than importing the optional dependency here.
    """
    pyautogui = sys.modules.get("pyautogui")
    return pyautogui is not None and isinstance(exc, pyautogui.FailSafeException)


def _clipboard_paste(text: str) -> None:
    """Type text via clipboard paste — works with all keyboard layouts.

    Uses platform-native clipboard commands (pbcopy/xclip/clip) and
    keyboard paste shortcuts. Falls back to pyautogui.typewrite on failure.
    """
    pag = _get_pyautogui()
    system = platform.system()

    try:
        if system == "Darwin":
            subprocess.run(["pbcopy"], input=text.encode(), check=True)  # nosec B603 B607
            pag.hotkey("command", "v")
        elif system == "Windows":
            subprocess.run(["clip"], input=text.encode(), check=True)  # nosec B603 B607
            pag.hotkey("ctrl", "v")
        else:
            subprocess.run(  # nosec B603 B607
                ["xclip", "-selection", "clipboard"],
                input=text.encode(),
                check=True,
            )
            pag.hotkey("ctrl", "v")
    except (subprocess.SubprocessError, FileNotFoundError):
        logger.warning("Clipboard paste failed, falling back to typewrite")
        pag.typewrite(text, interval=0.02)


# ---------------------------------------------------------------------------
# ScreenInputTools
# ---------------------------------------------------------------------------


class ScreenInputTools:
    """Keyboard and mouse tools for AI agents.

    Provides ``type_text``, ``press_key``, ``scroll``, and
    ``click_element`` tools. ``click_element`` uses any
    :class:`VisionProvider` to locate elements by description.

    Args:
        vision: Vision provider for element location (optional).
            Required for ``click_element``. Works with Gemini, OpenAI,
            Ollama, or any VisionProvider implementation.
        monitor: Monitor index for screenshots (1 = primary).

    Example::

        input_tools = ScreenInputTools(vision=vision_provider)

        channel = RealtimeVoiceChannel(
            "voice",
            tools=[*input_tools.definitions],
            tool_handler=input_tools.handler,
        )
    """

    def __init__(
        self,
        *,
        vision: VisionProvider | None = None,
        monitor: int = 1,
    ) -> None:
        self._vision = vision
        self._monitor = monitor

    @property
    def definitions(self) -> list[dict[str, Any]]:
        """Tool definitions. Includes click_element if vision is set."""
        tools = [TYPE_TEXT_TOOL, _build_press_key_tool(), SCROLL_TOOL]
        if self._vision is not None:
            tools.append(CLICK_ELEMENT_TOOL)
        return tools

    async def handler(
        self,
        name: str,
        arguments: dict[str, Any],
    ) -> str:
        """Unified tool handler.

        When the person stops the input with pyautogui's failsafe (mouse in
        a screen corner), the call answers an error the model reads instead
        of raising: nothing was typed or clicked, and every further call is
        refused the same way while the mouse stays there.
        """
        try:
            return await self._dispatch(name, arguments)
        except Exception as exc:
            if not _is_failsafe(exc):
                raise
            logger.warning("%s refused: pyautogui failsafe (mouse in a screen corner)", name)
            return json.dumps({"error": _FAILSAFE_ERROR})

    async def _dispatch(self, name: str, arguments: dict[str, Any]) -> str:
        """Run the tool *name* asks for."""
        from roomkit import UnservedToolCallError

        if name == "type_text":
            return self._type_text(arguments)
        if name == "press_key":
            return self._press_key(arguments)
        if name == "scroll":
            return self._scroll(arguments)
        if name == "click_element":
            return await self._click_element(arguments)
        raise UnservedToolCallError(f"tool {name!r} is not served here")

    @staticmethod
    def _type_text(args: dict[str, Any]) -> str:
        from roomkit.telemetry.redaction import redact

        text = str(args["text"])
        logger.debug("type_text(%s)", redact(text))
        _clipboard_paste(text)
        return f"Typed: {text!r}"

    @staticmethod
    def _press_key(args: dict[str, Any]) -> str:
        pag = _get_pyautogui()
        key = str(args["key"])
        logger.info("press_key(%r)", key)
        if "+" in key:
            keys = [k.strip() for k in key.split("+")]
            pag.hotkey(*keys)
            return f"Pressed key combo: {key}"
        pag.press(key)
        return f"Pressed key: {key}"

    @staticmethod
    def _scroll(args: dict[str, Any]) -> str:
        pag = _get_pyautogui()
        clicks = int(args["clicks"])
        logger.info("scroll(%d)", clicks)
        pag.scroll(clicks)
        return f"Scrolled {clicks} clicks."

    async def _click_element(self, args: dict[str, Any]) -> str:
        if self._vision is None:
            return "click_element unavailable: no vision provider."

        from roomkit.telemetry.redaction import log_content

        element = str(args["element"])
        button = args.get("button", "left")
        double = args.get("double", False)

        log_content(
            logger,
            logging.INFO,
            "click_element(button=%s, double=%s)",
            button,
            double,
            content=element,
        )
        coords = await _find_element(self._vision, element, self._monitor)
        if coords is None:
            return f"Could not find element: {element}"

        pag = _get_pyautogui()
        x, y = coords
        clicks = 2 if double else 1
        pag.click(x, y, clicks=clicks, button=button)

        action = "Double-clicked" if double else "Clicked"
        return f"{action} on '{element}' at ({x}, {y}). Call describe_screen to verify the result."
