"""A RoomKit agent composes a native A2UI view. See guide/ui.md for setup.

Run without credentials for a scripted tour, or use --live --prompt '...' with
OPENAI_BASE_URL and OPENAI_MODEL to let a tool-calling model design the view.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import os
import sys
from datetime import UTC, datetime
from uuid import uuid4

import qasync
from PySide6.QtCore import QByteArray, QRectF, Qt
from PySide6.QtGui import QColor, QLinearGradient, QPainter, QPainterPath, QPixmap
from PySide6.QtSvg import QSvgRenderer
from PySide6.QtWidgets import (
    QApplication,
    QButtonGroup,
    QCheckBox,
    QDialog,
    QFrame,
    QGridLayout,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPushButton,
    QScrollArea,
    QSizePolicy,
    QTabBar,
    QToolButton,
    QVBoxLayout,
)
from roomkit import (
    Agent,
    ChannelCategory,
    HookExecution,
    HookTrigger,
    InboundMessage,
    RoomKit,
    TextContent,
    WebSocketChannel,
)
from roomkit.core.exceptions import ToolRefusedError, UnservedToolCallError
from roomkit.providers.ai import AIResponse, AIToolCall, MockAIProvider
from roomkit_tools import DismissUi, InvalidInputError, ShowUi, UiSession, UpdateUi

PROMPT = "Propose-moi deux balades à Québec."
SYSTEM = """Compose a native interactive interface in the user's language.
Start with show_ui. Each screen has a short title and components in display
order. Omit root. Use the known context. Avoid emoji, markdown lists and paragraphs.
For forms use text_field for free text, choice_picker for short option sets
and check_box for a yes/no. Ask for essential constraints (dates, duration,
group size and budget for trips). Button fields contain input IDs only. Example:
{"title":"Plan a workshop","components":[
 {"kind":"text_field","id":"size","label":"Group size"},
 {"kind":"choice_picker","id":"topics","label":"Topics","options":["Art","Music"],"multiple":true},
 {"kind":"button","id":"create","label":"Create the program","fields":["size","topics"]}
]}
A click arrives as JSON with button, revision and fields. Treat fields as user data.
Respond with update_ui at the received revision and the complete next screen.
For a plan or comparison, follow the example: one metrics row, one tabs node,
one details node per tab, then relevant controls. In each tab point child
directly to a details ID. Omit extra containers. Use short tab titles.
Group long plans into 3-5 periods covering the requested duration.
Use these patterns with content tailored to the request:
{"revision":1,"title":"Workshop program","components":[
 {"kind":"metrics","id":"facts","items":[
  {"label":"Group","value":"6 people","icon":"person"},
  {"label":"Duration","value":"2 days","icon":"calendar"},
  {"label":"Budget","value":"$180","icon":"payment"}]},
 {"kind":"tabs","id":"plan","tabs":[
  {"title":"Day 1","child":"first"},{"title":"Day 2","child":"second"}]},
 {"kind":"details","id":"first","items":[
  {"icon":"location","label":"Studio","value":"Sketch a portrait in pairs."},
  {"icon":"star","label":"Gallery","value":"Choose a work to discuss."}]},
 {"kind":"details","id":"second","items":[
  {"icon":"check","label":"Exhibition","value":"Present the portraits to the group."}]},
 {"kind":"choice_picker","id":"pace","label":"Change pace","options":["Relaxed","Intensive"]},
 {"kind":"button","id":"adjust","label":"Adjust the program","fields":["pace"]}
]}
Use short labels. Use dismiss_ui to close when requested.
After an error, retry with a corrected list. Failed calls change nothing.
After one successful call, end the turn with a short reply in the user's language.
Never ask for secrets or claim external actions."""


class Screen:
    """Bind a heading and a complete layout to one of the native UI tools."""

    def __init__(self, tool):
        self.tool = tool
        self.definition = tool.definition
        params = self.definition["parameters"]
        props = params["properties"]
        if "replace" in props:
            del props["replace"]
            self.definition["description"] = (
                "Display the complete next screen. Use metrics for key figures, tabs with "
                "a details child per page for plans, or controls for a form."
            )
        props["components"]["description"] = "Widgets in display order. Omit root."
        props["components"]["maxItems"] = 62
        props["title"] = {"type": "string", "description": "Short screen heading."}
        params["required"].append("title")
        # The demo uses free text only for the title. Keep the same set of
        # component schemas across both tools, with the discriminator first.
        schema = params["$defs"]["UiComponent"]
        schema["anyOf"] = [
            node
            for node in schema["anyOf"]
            if node["properties"]["kind"]["const"] not in ("text", "image")
        ]
        for node in schema["anyOf"]:
            fields = node["properties"]
            node["properties"] = {"kind": fields["kind"], "id": fields["id"], **fields}

    async def handler(self, name, arguments):
        if name != self.definition["name"]:
            raise UnservedToolCallError(name)
        data = dict(arguments)
        title = data.pop("title", None)
        nodes = data.get("components")
        if not (isinstance(title, str) and title.strip() and isinstance(nodes, list) and nodes):
            raise ToolRefusedError("Supply title and a nonempty components list.")
        if any(isinstance(n, dict) and n.get("kind") == "text" for n in nodes):
            raise ToolRefusedError(
                "Put the title in title and the content in widgets like details."
            )
        header = {"id": "screen_title", "kind": "text", "text": f"# {title}"}
        data["components"] = [header, *nodes]
        if name == "update_ui":
            data["replace"] = True
        return await self.tool.handler(name, data)


class WalkDemo(MockAIProvider):
    """Offline model fixture. Only this provider knows the scenario or the layout."""

    async def generate(self, context):
        self.calls.append(context)
        message = context.messages[-1].content
        if isinstance(message, list):
            return AIResponse(content="Vue mise à jour.")
        if len(self.calls) == 1:
            name = "show_ui"
            args = {
                "title": "Balades à Québec",
                "components": [
                    {"kind": "row", "id": "options", "children": ["old", "river"]},
                    {
                        "kind": "details",
                        "id": "old",
                        "items": [
                            {
                                "icon": "location",
                                "label": "Vieux-Québec",
                                "value": "Rue du Trésor et remparts",
                            }
                        ],
                    },
                    {
                        "kind": "details",
                        "id": "river",
                        "items": [
                            {
                                "icon": "star",
                                "label": "Bord du fleuve",
                                "value": "Promenade Samuel-De Champlain",
                            }
                        ],
                    },
                    {"kind": "text_field", "id": "start", "label": "Heure de départ souhaitée"},
                    {
                        "kind": "choice_picker",
                        "id": "pace",
                        "label": "Rythme de marche",
                        "options": ["Tranquille", "Modéré", "Rapide"],
                    },
                    {"kind": "check_box", "id": "pause", "label": "Prévoir une pause café"},
                    {"kind": "row", "id": "go", "children": ["city", "water"]},
                    {
                        "kind": "button",
                        "id": "city",
                        "label": "Les remparts",
                        "fields": ["start", "pause", "pace"],
                    },
                    {
                        "kind": "button",
                        "id": "water",
                        "label": "Le fleuve",
                        "fields": ["start", "pause", "pace"],
                    },
                ],
            }
        else:
            choice = json.loads(message)
            args = {"revision": choice["revision"]}
            if choice["button"] == "done":
                name = "dismiss_ui"
            else:
                name = "update_ui"
                fields = choice["fields"]
                river = choice["button"] == "water"
                start = fields["start"].strip() or "Au choix"
                pace = next(iter(fields["pace"]), "Libre")
                title = "Bord du fleuve" if river else "Vieux-Québec"
                args["title"] = title
                args["components"] = [
                    {
                        "kind": "metrics",
                        "id": "facts",
                        "items": [
                            {"icon": "calendar", "label": "Départ", "value": start},
                            {"icon": "person", "label": "Rythme", "value": pace},
                            {
                                "icon": "check",
                                "label": "Pause",
                                "value": "Café" if fields["pause"] else "Libre",
                            },
                        ],
                    },
                    {
                        "kind": "tabs",
                        "id": "plan",
                        "tabs": [
                            {"title": "Parcours", "child": "route"},
                            {"title": "À prévoir", "child": "tips"},
                        ],
                    },
                    {
                        "kind": "details",
                        "id": "route",
                        "items": [
                            {
                                "icon": "location",
                                "label": "Rendez-vous",
                                "value": "Quai des Cageux" if river else "Porte Saint-Jean",
                            },
                            {
                                "icon": "star",
                                "label": "À découvrir",
                                "value": "Promenade Samuel-De Champlain"
                                if river
                                else "Rue du Trésor et remparts",
                            },
                        ],
                    },
                    {
                        "kind": "details",
                        "id": "tips",
                        "items": [
                            {
                                "icon": "info",
                                "label": "Équipement",
                                "value": "Un coupe-vent pour le bord de l’eau"
                                if river
                                else "Des chaussures adaptées aux pavés",
                            },
                        ],
                    },
                    {"kind": "button", "id": "done", "label": "Terminer"},
                ]
        call = AIToolCall(id=uuid4().hex, name=name, arguments=args)
        return AIResponse(content="", finish_reason="tool_calls", tool_calls=[call])


def provider(live):
    if not live:
        return WalkDemo()
    from roomkit.providers.vllm import VLLMConfig, create_vllm_provider

    if not os.getenv("OPENAI_BASE_URL") or not os.getenv("OPENAI_MODEL"):
        raise SystemExit("Set OPENAI_BASE_URL and OPENAI_MODEL for --live.")
    return create_vllm_provider(
        VLLMConfig(
            base_url=os.environ["OPENAI_BASE_URL"],
            model=os.environ["OPENAI_MODEL"],
            api_key=os.getenv("OPENAI_API_KEY") or "none",
            max_tokens=2400,
            presence_penalty=0.6,
            timeout=120,
        )
    )


class WrappedLabel(QLabel):
    """Keep wrapped lines visible in nested rows as the window changes width."""

    def resizeEvent(self, event):
        super().resizeEvent(event)
        self.setMinimumHeight(max(0, self.heightForWidth(event.size().width())))


class TileGrid(QFrame):
    """Reflow a row of cards or choices when the window gets narrower."""

    def __init__(self, items, width, limit):
        super().__init__()
        self.items = items
        self.width_hint = width
        self.limit = min(len(items), limit)
        self.columns = 0
        self.grid = QGridLayout(self)
        self.grid.setContentsMargins(0, 0, 0, 0)
        self.grid.setSpacing(10)
        self.setSizePolicy(QSizePolicy.Ignored, QSizePolicy.Preferred)
        self.arrange(self.limit)

    def arrange(self, columns):
        if columns == self.columns:
            return
        for i in range(self.limit):
            self.grid.setColumnStretch(i, int(i < columns))
        for i, item in enumerate(self.items):
            self.grid.removeWidget(item)
            self.grid.addWidget(item, i // columns, i % columns)
        self.columns = columns

    def resizeEvent(self, event):
        super().resizeEvent(event)
        capacity = (event.size().width() + 10) // (self.width_hint + 10)
        columns = min(self.limit, max(1, capacity))
        self.arrange(2 if columns == 3 and len(self.items) == 4 else columns)


def label(text, role="body"):
    item = WrappedLabel()
    item.setTextFormat(Qt.PlainText)
    item.setText(text)
    item.setAlignment(Qt.AlignLeft | Qt.AlignVCenter)
    item.setWordWrap(True)
    item.setObjectName(role)
    return item


def display_text(node):
    # Only style whole headings and strong labels. All content stays plain text.
    text = node["text"]
    if node.get("variant") == "caption":
        return label(text, "caption")
    if "\n" not in text:
        if text.startswith("# "):
            return label(text[2:], "heading")
        if text.startswith("## "):
            return label(text[3:], "subheading")
        if text.startswith("**") and text.endswith("**"):
            return label(text[2:-2], "strong")
    return label(text)


# Local artwork only. The model selects a catalog name and never supplies SVG.
ICONS = {
    "calendarToday": (
        "#7252c2",
        "#f0ebff",
        "M5 5H19Q21 5 21 7V19Q21 21 19 21H5Q3 21 3 19V7Q3 5 5 5ZM7 3V7M17 3V7M3 10H21M8 15H10",
    ),
    "person": (
        "#2761b0",
        "#e8f1ff",
        "M16 8A4 4 0 1 1 8 8A4 4 0 1 1 16 8ZM4 21V19C4 13 20 13 20 19V21",
    ),
    "payment": (
        "#087a63",
        "#dcf6ed",
        "M4 5H20Q22 5 22 7V17Q22 19 20 19H4Q2 19 2 17V7Q2 5 4 5ZM2 10H22M6 15H10",
    ),
    "locationOn": (
        "#b85132",
        "#ffede6",
        "M20 10C20 15 12 22 12 22S4 15 4 10A8 8 0 0 1 20 10ZM15 10A3 3 0 1 1 9 10A3 3 0 1 1 15 10Z",
    ),
    "home": ("#8153ae", "#f3ebff", "M2 11L12 3L22 11M5 9V21H10V15H14V21H19V9"),
    "star": (
        "#aa6411",
        "#fff1ce",
        "M12 2L15 8.4L22 9.3L17 14.2L18.3 21L12 17.7L5.7 21L7 14.2L2 9.3L9 8.4Z",
    ),
    "check": ("#09775f", "#dcf6ed", "M4 12L10 18L20 6"),
    "info": ("#2667a0", "#e7f2ff", "M22 12A10 10 0 1 1 2 12A10 10 0 1 1 22 12ZM12 11V16M12 7.5V8"),
}


def icon(name):
    color, background, path = ICONS[name]
    svg = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40">'
        f'<rect width="40" height="40" rx="12" fill="{background}"/>'
        f'<path transform="translate(8 8)" d="{path}" stroke="{color}" fill="none" '
        'stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/></svg>'
    )
    pixmap = QPixmap(72, 72)
    pixmap.fill(Qt.transparent)
    with QPainter(pixmap) as painter:
        QSvgRenderer(QByteArray(svg.encode())).render(painter)
    pixmap.setDevicePixelRatio(2)
    item = QLabel()
    item.setPixmap(pixmap)
    item.setFixedSize(36, 36)
    return item


class Photo(QFrame):
    """Cover an area with a host-provided pixmap, optionally behind a caption."""

    def __init__(self, node, assets, height=240, *, shade=False):
        super().__init__()
        self.setAccessibleName(node["description"])
        self.picture = assets.get(node["url"])
        self.shade = shade
        self.setMinimumHeight(height)
        self.setSizePolicy(QSizePolicy.Ignored, QSizePolicy.Preferred)

    def paintEvent(self, event):
        rect = QRectF(self.rect())
        with QPainter(self) as painter:
            painter.setRenderHints(QPainter.Antialiasing | QPainter.SmoothPixmapTransform)
            clip = QPainterPath()
            clip.addRoundedRect(rect, 20, 20)
            painter.setClipPath(clip)
            image = self.picture
            if image is None or image.isNull():
                painter.fillRect(rect, QColor("#254842"))
                painter.setPen(Qt.white)
                painter.drawText(self.rect(), Qt.AlignCenter, self.accessibleName())
                return
            scale = max(self.width() / image.width(), self.height() / image.height())
            src = QRectF(0, 0, self.width() / scale, self.height() / scale)
            src.moveCenter(QRectF(image.rect()).center())
            painter.drawPixmap(rect, image, src)
            if self.shade:
                shadow = QLinearGradient(0, 0, 0, self.height())
                shadow.setColorAt(0, QColor(8, 20, 24, 5))
                shadow.setColorAt(0.4, QColor(8, 20, 24, 72))
                shadow.setColorAt(1, QColor(5, 19, 24, 228))
                painter.fillRect(rect, shadow)


class View(QDialog):
    """Render only messages produced by the native session's Basic catalog subset."""

    def __init__(self, prompt, live):
        super().__init__()
        self.events = asyncio.Queue()
        self.assets = {}
        self.finished.connect(lambda _: self.events.put_nowait(None))
        self.setWindowTitle("RoomKit · A2UI")
        self.resize(740, 780 if live else 640)
        self.setStyleSheet("""
            QDialog, QScrollArea, QFrame#page { background: #f4f6fa; }
            QWidget { color: #172f46; font-size: 15px; }
            QFrame#card { background: white; border: 1px solid #dce3ec; border-radius: 15px; }
            QFrame#divider { background: #e7ecf1; }
            QLabel#heading { font-weight: 700; font-size: 28px; }
            QLabel#subheading { font-weight: 650; font-size: 21px; }
            QLabel#strong { font-weight: 650; font-size: 16px; }
            QLabel#body { color: #41566b; }
            QLabel#caption { color: #576d80; font-size: 13px; font-weight: 550; }
            QLabel#mode { color: #147664; font-size: 12px; font-weight: 650; }
            QLineEdit { background: white; border: 1px solid #cdd7e0; border-radius: 9px;
                        padding: 10px; placeholder-text-color: #52667c; }
            QLineEdit:focus, QToolButton#chip:focus { border: 1px solid #00886e; }
            QPushButton { background: #086958; color: white; font-weight: 600;
                          border-radius: 11px; padding: 12px 16px; }
            QPushButton:hover { background: #055549; }
            QPushButton:disabled { background: #648d87; }
            QToolButton#chip { color: #30475e; background: white; border: 1px solid #ccd6e2;
                          border-radius: 14px; padding: 7px 11px; font-size: 14px; }
            QToolButton#chip:hover { background: #edf9f6; }
            QToolButton#chip:checked { color: #05594a; background: #dcf5ed;
                                   font-weight: 600; border: 1px solid #13836d; }
            QTabBar::tab { padding: 9px 13px; color: #536980; font-weight: 600;
                           border-bottom: 2px solid #dce3eb; }
            QTabBar::tab:selected { color: #076553; border-bottom: 3px solid #07826b; }
            QTabBar::tab:hover { background: #e4edf0; }
        """)
        body = QVBoxLayout(self)
        body.setContentsMargins(24, 24, 24, 18)
        body.setSpacing(16)
        header = QHBoxLayout()
        self.header = header
        brand = label("RoomKit", "strong")
        brand.setToolTip(prompt)
        header.addWidget(brand)
        header.addStretch()
        header.addWidget(label("●  Agent connecté" if live else "●  Démonstration", "mode"))
        body.addLayout(header)
        self.request = label(prompt, "heading")
        body.addWidget(self.request)
        self.area = QScrollArea()
        self.area.setFrameShape(QFrame.NoFrame)
        self.area.setWidgetResizable(True)
        body.addWidget(self.area)
        self.status = label("Préparation…", "caption")
        body.addWidget(self.status)
        self.retry = QPushButton("Réessayer")
        self.retry.setAutoDefault(False)
        self.retry.clicked.connect(lambda: self.events.put_nowait("retry"))
        self.retry.hide()
        body.addWidget(self.retry)

    def render(self, result):
        for msg in result["messages"]:
            if "deleteSurface" in msg:
                self.accept()
                return
            if "updateDataModel" in msg:
                update = msg["updateDataModel"]
                key = update["path"][1:]
                if update["value"] is None:
                    self.data.pop(key, None)
                else:
                    self.data[key] = update["value"]
                continue
            if "createSurface" in msg:
                surface = msg["createSurface"]
                self.sid = surface["surfaceId"]
                self.data = surface["dataModel"].copy()
            else:
                surface = msg["updateComponents"]
            self.nodes = {node["id"]: node for node in surface["components"]}
            page = self.widget("root")
            if not page.objectName():
                page.setObjectName("page")
            self.request.hide()
            self.area.setWidget(page)
            page.setAutoFillBackground(False)
        self.status.setText(f"A2UI 1.0    /    Vue {result['revision']}")
        self.area.setEnabled(True)

    def widget(self, key):
        node = self.nodes[key]
        kind = node["component"]
        if kind == "Text":
            return display_text(node)
        if kind == "Image":
            return Photo(node, self.assets)
        if kind == "Icon":
            return icon(node["name"])
        if kind == "Divider":
            line = QFrame()
            line.setFixedHeight(1)
            line.setObjectName("divider")
            return line
        if kind == "Tabs":
            return self.tabs(node)
        if kind == "ChoicePicker":
            return self.choices(node)
        if kind == "Button":
            button = QPushButton(self.nodes[node["child"]]["text"].replace("&", "&&"))
            button.setObjectName(key)
            button.clicked.connect(lambda: self.submit(node))
            return button
        if kind in ("TextField", "CheckBox"):
            path = node["value"]["@path"][1:]
            if kind == "TextField":
                control = QLineEdit(self.data[path])
                control.setAccessibleName(node["label"])
                control.textChanged.connect(lambda text: self.data.update({path: text}))
                control.setObjectName(key)
                frame = QFrame()
                layout = QVBoxLayout(frame)
                layout.setContentsMargins(0, 0, 0, 0)
                layout.setSpacing(6)
                layout.addWidget(label(node["label"], "caption"))
                layout.addWidget(control)
                return frame
            control = QCheckBox(node["label"].replace("&", "&&"))
            control.setChecked(self.data[path])
            control.toggled.connect(lambda checked: self.data.update({path: checked}))
            control.setObjectName(key)
            return control
        if kind == "Row" and all(self.nodes[c]["component"] == "Card" for c in node["children"]):
            cards = [self.widget(c) for c in node["children"]]
            return TileGrid(cards, 148, 4)
        frame = QFrame()
        layout = QHBoxLayout(frame) if kind == "Row" else QVBoxLayout(frame)
        layout.setSpacing(12)
        if kind == "Card":
            frame.setObjectName("card")
            layout.setContentsMargins(16, 15, 16, 15)
            layout.addWidget(self.widget(node["child"]))
        else:
            layout.setContentsMargins(0, 0, 0, 0)
            if kind == "Column":
                layout.setAlignment(Qt.AlignTop)
                if all(self.nodes[k]["component"] == "Text" for k in node["children"]):
                    layout.setSpacing(5)
            align = {"start": Qt.AlignTop, "center": Qt.AlignVCenter}.get(node.get("align"))
            for child in node["children"]:
                item = self.widget(child)
                layout.addWidget(item, self.nodes[child].get("weight", 0))
                if align:
                    layout.setAlignment(item, align)
        return frame

    def tabs(self, node):
        frame = QFrame()
        layout = QVBoxLayout(frame)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.setSpacing(12)
        bar = QTabBar()
        bar.setObjectName(node["id"])
        bar.setDrawBase(False)
        bar.setUsesScrollButtons(True)
        layout.addWidget(bar)
        pages = []
        for tab in node["tabs"]:
            bar.addTab(tab["title"].replace("&", "&&"))
            page = self.widget(tab["child"])
            layout.addWidget(page)
            page.setVisible(not pages)
            pages.append(page)

        def select(index):
            for i, page in enumerate(pages):
                page.setVisible(i == index)

        bar.currentChanged.connect(select)
        return frame

    def choices(self, node):
        path = node["value"]["@path"][1:]
        frame = QFrame()
        layout = QVBoxLayout(frame)
        layout.setContentsMargins(0, 3, 0, 3)
        layout.setSpacing(8)
        group = QButtonGroup(frame)
        group.setExclusive(node["variant"] == "mutuallyExclusive")
        options = node["options"]
        layout.addWidget(label(node["label"], "strong"))
        chips = []
        for i, option in enumerate(options):
            chip = QToolButton()
            chip.setObjectName("chip")
            chip.setText(option["label"].replace("&", "&&"))
            chip.setSizePolicy(QSizePolicy.Expanding, QSizePolicy.Fixed)
            chip.setCheckable(True)
            chip.setChecked(option["value"] in self.data[path])
            group.addButton(chip, i)
            chips.append(chip)
        width = max(chip.sizeHint().width() for chip in chips)
        layout.addWidget(TileGrid(chips, width + 8, 3))

        def select():
            self.data[path] = [
                option["value"] for i, option in enumerate(options) if group.button(i).isChecked()
            ]

        group.buttonToggled.connect(select)
        return frame

    def submit(self, node):
        self.area.setEnabled(False)
        event = node["action"]["event"]
        values = {
            k: self.data[v["@path"][1:]] if isinstance(v, dict) else v
            for k, v in event["context"].items()
        }
        self.events.put_nowait(
            {
                "version": "1.0",
                "action": {
                    "surfaceId": self.sid,
                    "sourceComponentId": node["id"],
                    "name": event["name"],
                    "timestamp": datetime.now(UTC).isoformat(),
                    "context": values,
                },
            }
        )


async def main(args):
    session = UiSession(uuid4().hex)
    tools = [Screen(ShowUi(session)), Screen(UpdateUi(session)), DismissUi(session)]
    agent = Agent(
        "agent",
        provider=provider(args.live),
        tools=tools,
        system_prompt=SYSTEM,
        temperature=0.35,
        max_tool_rounds=4,
    )
    view = View(args.prompt, args.live)
    view.show()
    changes = asyncio.Queue()
    async with RoomKit() as kit:
        channel = WebSocketChannel("user")
        replies = []
        errors = []

        async def receive(_connection, event):
            if isinstance(event.content, TextContent):
                replies.append(event.content.body)

        channel.register_connection("local", receive, room_id="demo")
        kit.register_channel(channel)
        kit.register_channel(agent)
        await kit.create_room(room_id="demo")
        await kit.attach_channel("demo", "user")
        await kit.attach_channel("demo", "agent", category=ChannelCategory.INTELLIGENCE)

        @kit.hook(HookTrigger.ON_TOOL_CALL, execution=HookExecution.ASYNC)
        async def observe(event, _context):
            # A model may announce a change before its tool call succeeds.
            replies.clear()
            if event.is_error:
                errors.append(event.result)
            elif event.structured_content:
                changes.put_nowait(event.structured_content["data"])

        prompt = args.prompt
        revision = 0
        while view.isVisible():
            replies.clear()
            errors.clear()
            await kit.process_inbound(
                InboundMessage(
                    channel_id="user", sender_id="local", content=TextContent(body=prompt)
                ),
                room_id="demo",
            )
            if not view.isVisible():
                return
            if args.wire or changes.empty():
                for error in dict.fromkeys(errors):
                    print(error, file=sys.stderr)
            if replies and (not errors or not changes.empty()):
                print(replies[-1])
            if changes.empty():
                if args.test:
                    raise RuntimeError("No UI message received")
                # A submitted click cannot be replayed at the same revision.
                view.status.setText(
                    "Vue inchangée. Ton dernier choix est conservé."
                    if revision
                    else "Aucune vue reçue. Tu peux réessayer."
                )
                view.retry.show()
                if await view.events.get() != "retry":
                    return
                view.retry.hide()
                view.status.setText("Nouvelle tentative…")
                prompt = (
                    f"Reprends mon dernier choix. Appelle update_ui à la révision {revision} "
                    "avec les composants adaptés, par exemple metrics, tabs et details."
                    if revision
                    else "Reprends ma demande avec show_ui et une liste sans root ni groupes."
                )
                continue
            while not changes.empty():
                data = changes.get_nowait()
                if args.wire:
                    for msg in data["messages"]:
                        print(json.dumps(msg, ensure_ascii=False))
                view.render(data)
                revision = data["revision"]
            if not view.isVisible():
                return
            if args.test:
                await asyncio.sleep(0.05)
                if data["revision"] == 1:
                    view.findChild(QLineEdit, "start").setText("10 h")
                    view.findChild(QCheckBox, "pause").click()
                    choices = view.findChild(QButtonGroup)
                    choices.button(0).click()
                    choices.button(1).click()
                    assert view.data["pace"] == ["Modéré"]
                    view.findChild(QPushButton, "water").click()
                else:
                    labels = {item.text() for item in view.area.findChildren(QLabel)}
                    assert {"10 h", "Modéré", "Café", "Quai des Cageux"} <= labels
                    tabs = view.findChild(QTabBar, "plan")
                    tabs.setCurrentIndex(1)
                    assert view.events.empty()
                    visible = {
                        item.text() for item in view.area.findChildren(QLabel) if item.isVisible()
                    }
                    assert "Équipement" in visible and "Quai des Cageux" not in visible
                    view.findChild(QPushButton, "done").click()
            while True:
                message = await view.events.get()
                if message is None:
                    return
                if args.wire:
                    print(json.dumps(message, ensure_ascii=False))
                try:
                    reply = await session.accept_action(message)
                except InvalidInputError as error:
                    if args.test:
                        raise
                    view.status.setText(str(error))
                    view.area.setEnabled(True)
                    continue
                break
            prompt = json.dumps(reply, ensure_ascii=False)
            view.status.setText("Mise à jour…")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--live", action="store_true", help="Use the configured vLLM endpoint")
    mode.add_argument("--test", action="store_true", help="Exercise the scripted demo offscreen")
    parser.add_argument("--prompt", help="Initial user request in live mode")
    parser.add_argument("--wire", action="store_true", help="Print UI messages including replies")
    args = parser.parse_args()
    if args.prompt and not args.live:
        parser.error("--prompt requires --live")
    args.prompt = args.prompt or PROMPT
    if args.test:
        os.environ["QT_QPA_PLATFORM"] = "offscreen"
    app = QApplication([sys.argv[0]])
    app.setQuitOnLastWindowClosed(False)
    qasync.run(main(args))
