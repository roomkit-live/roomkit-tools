"""A travel theme for the standard A2UI layouts emitted by pages.py."""

from __future__ import annotations

import asyncio
import sys

from PySide6.QtCore import (
    QByteArray,
    QEasingCurve,
    QEvent,
    QProcess,
    QPropertyAnimation,
    QSize,
    Qt,
    QTimer,
)
from PySide6.QtGui import QColor, QIcon, QPainter, QPixmap
from PySide6.QtSvg import QSvgRenderer
from PySide6.QtWidgets import (
    QFrame,
    QGraphicsOpacityEffect,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPushButton,
    QSizePolicy,
    QVBoxLayout,
)
from roomkit_ui import Photo, TileGrid, View, label

from .pages import CATALOG, PHOTOS
from .voice import Voice

GLYPHS = {
    "sound": "M3 9H7L12 5V19L7 15H3ZM16 8Q20 12 16 16M19 5Q26 12 19 19",
    "mute": "M3 9H7L12 5V19L7 15H3ZM16 10L21 15M21 10L16 15",
    "mic": "M9 5A3 3 0 0 1 15 5V12A3 3 0 0 1 9 12ZM5 10V12A7 7 0 0 0 19 12V10M12 19V22",
    "mic_off": (
        "M3 3L21 21M9 5A3 3 0 0 1 15 5V11M9 9V12A3 3 0 0 0 14 14"
        "M5 10V12A7 7 0 0 0 17 17M19 13V10M12 19V22"
    ),
    "send": "M5 12H19M13 6L19 12L13 18",
    "cancel": "M6 6L18 18M6 18L18 6",
    "compass": "M2 12A10 10 0 1 0 22 12A10 10 0 1 0 2 12M17 7L14 14L7 17L10 10Z",
}


def glyph(name, color="#12493d"):
    svg = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">'
        f'<path d="{GLYPHS[name]}" stroke="{color}" fill="none" '
        'stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>'
    )
    image = QPixmap(72, 72)
    image.fill(Qt.transparent)
    with QPainter(image) as painter:
        QSvgRenderer(QByteArray(svg.encode())).render(painter)
    image.setDevicePixelRatio(2)
    return QIcon(image)


STYLE = """
QDialog, QScrollArea, QFrame#page { background: #f8f8f4; }
QLabel#brand { font-family: Georgia; font-size: 24px; color: #113e35; font-weight: 700; }
QLabel#mode, QLabel#caption { color: #55716a; font-size: 13px; }
QLabel#eyebrow { color: #f7e7b8; font-weight: 700; font-size: 12px; letter-spacing: 2px; }
QLabel#question { font-family: Georgia; color: white; font-size: 39px; font-weight: 700; }
QLabel#trip { font-family: Georgia; color: #123f35; font-size: 35px; font-weight: 700; }
QLabel#location { color: #167560; font-weight: 650; font-size: 12px; letter-spacing: 1.8px; }
QLabel#overview { color: #436058; font-size: 16px; }
QLabel#stop { font-family: Georgia; color: white; font-weight: 700; font-size: 28px; }
QLabel#advice { color: white; font-size: 17px; font-weight: 500; }
QLabel#destination { color: white; font-size: 22px; font-weight: 700; }
QLabel#hint { font-size: 15px; color: #f8f9f6; }
QLabel#section { font-size: 17px; color: #133f35; font-weight: 650; }
QLabel#arrow { background: rgba(255,255,255,220); border-radius: 15px; }
QPushButton { background: #095e4d; border-radius: 18px; }
QPushButton#sound { background: #e8efe9; color: #12493d; font-size: 13px; padding: 9px 14px; }
QPushButton#sound:hover { background: #deebe3; }
QPushButton#sound:checked { background: #b9ecd9; }
QLabel#summary { color: #175647; font-size: 14px; font-weight: 550;
                 padding: 8px 14px; background: #e6efe8; border-radius: 13px; }
QPushButton#pick { background: transparent; border: 2px solid transparent;
                  border-radius: 23px; padding: 1px; }
QPushButton#pick:hover, QPushButton#pick:focus { border-color: #13715c; }
QPushButton#pick:hover QLabel#arrow { background: #a6f1ce; }
QFrame#composer { background: #ffffff; border: 1px solid #d6dfd7; border-radius: 28px; }
QLineEdit, QLineEdit:focus { color: #15332e; font-size: 16px; border: none; padding: 4px; }
QLineEdit:disabled { background: white; }
QPushButton#mic { background: #def1e9; border-radius: 21px; }
QPushButton#mic:hover { background: #c4ebde; }
QPushButton#mic:checked { background: #f8dcd4; }
QPushButton#send { border-radius: 21px; padding: 0; }
QPushButton#send:disabled { background: #86a59c; }
QFrame#card { border-color: #e0e7dd; }
QTabBar::tab { font-size: 15px; }
"""


class Meter(QFrame):
    """A short history of the microphone level, sampled while recording."""

    def __init__(self):
        super().__init__()
        self.setFixedSize(96, 32)
        self.bars = [0] * 24
        self.hide()

    def push(self, level):
        self.bars = [*self.bars[1:], level]
        self.update()

    def paintEvent(self, event):
        with QPainter(self) as painter:
            for i, value in enumerate(self.bars):
                height = 2 + int(value * 28)
                painter.fillRect(i * 4, 16 - height // 2, 3, height, QColor("#09745b"))


class TravelView(View):
    def __init__(self, live, speak):
        super().__init__("Voyage", live)
        self.setWindowTitle("RoomKit · Voyages")
        self.resize(942, 818)
        self.setMinimumWidth(430)
        self.setStyleSheet(self.styleSheet() + STYLE)
        self.assets = {
            f"asset://roomkit/{key}": QPixmap(str(PHOTOS / f"{key}.jpg")) for key in CATALOG
        }
        self.revision = 0
        self.voice = Voice()
        self.recording = None
        self.read_aloud = speak and self.voice.available
        self.finished.connect(self.stop_voice)
        body = self.layout()
        body.setContentsMargins(24, 18, 24, 14)
        body.setSpacing(12)
        brand = self.header.itemAt(0).widget()
        brand.setObjectName("brand")
        brand.setText("Voyages")
        mark = QLabel()
        mark.setPixmap(glyph("compass").pixmap(30, 30))
        self.header.insertWidget(0, mark)
        self.signature = label("par RoomKit", "caption")
        self.header.insertWidget(2, self.signature)
        self.header.itemAt(4).widget().hide()
        self.hands_free = QPushButton(glyph("mic"), "  Mains libres")
        self.hands_free.setToolTip("Écouter après chaque question et envoyer après une pause")
        self.hands_free.setObjectName("sound")
        self.hands_free.setVisible(self.voice.available)
        self.hands_free.setCursor(Qt.PointingHandCursor)
        self.hands_free.setCheckable(True)
        self.hands_free.setAutoDefault(False)
        self.hands_free.clicked.connect(self.toggle_hands_free)
        self.header.addWidget(self.hands_free)
        self.voice.player.finished.connect(self.after_speech)
        self.sound = QPushButton()
        self.sound.setAutoDefault(False)
        self.sound.setObjectName("sound")
        self.sound.setCursor(Qt.PointingHandCursor)
        self.sound.setVisible(self.voice.available)
        self.sound.clicked.connect(self.toggle_sound)
        self.header.addWidget(self.sound)
        self.update_sound()
        self.composer = QFrame()
        self.composer.setObjectName("composer")
        box = QHBoxLayout(self.composer)
        box.setContentsMargins(8, 7, 8, 7)
        box.setSpacing(12)
        self.mic = QPushButton(glyph("mic"), "")
        self.mic.setObjectName("mic")
        self.mic.setAccessibleName("Dicter une réponse")
        self.mic.setToolTip("Parler puis marquer une pause pour envoyer")
        self.mic.setCheckable(True)
        self.mic.clicked.connect(self.toggle_mic)
        self.field = QLineEdit()
        self.field.setMaxLength(500)
        self.field.returnPressed.connect(self.send_text)
        self.send = QPushButton(glyph("send", "white"), "")
        self.send.setObjectName("send")
        self.send.clicked.connect(self.send_text)
        for button in (self.mic, self.send):
            button.setIconSize(QSize(23, 23))
            button.setFixedSize(42, 42)
            button.setAutoDefault(False)
            button.setCursor(Qt.PointingHandCursor)
        box.addWidget(self.mic)
        box.addWidget(self.field, 1)
        self.meter = Meter()
        box.addWidget(self.meter)
        box.addWidget(self.send)
        self.waiting = QTimer(self)
        self.waiting.setInterval(420)
        self.waiting.timeout.connect(self.progress)
        self.field.textChanged.connect(lambda s: self.send.setEnabled(bool(s.strip())))
        body.insertWidget(body.indexOf(self.status), self.composer)
        self.area.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self.status.setAlignment(Qt.AlignCenter)

    def widget(self, key):
        if key == "root":
            page = QFrame()
            box = QVBoxLayout(page)
            box.setContentsMargins(0, 0, 0, 0)
            box.setSpacing(14)
            for child in self.nodes[key]["children"]:
                if child == "send" or child.startswith("answer"):
                    continue  # Pinned below the scroll area.
                if child == "choices":
                    row = self.nodes[child]["children"]
                    text = "Quelques idées de départ" if self.revision == 1 else "À toi de choisir"
                    box.addWidget(label(text, "section"))
                    box.addWidget(TileGrid([self.option(c) for c in row], 218, 3), 4)
                elif child == "facts" and "choices" in self.nodes:
                    # Keep the photos prominent while the trip is still being shaped.
                    facts = []
                    for entry in self.nodes[child]["children"]:
                        name = self.nodes[f"{entry}:label"]["text"]
                        value = self.nodes[f"{entry}:value"]["text"].removeprefix("## ")
                        facts.append(f"{name}  {value}")
                    box.addWidget(label("     ·     ".join(facts), "summary"))
                elif child == "hero" and "itinerary" in self.nodes:
                    # The active day gets the full photo. The cover and first stop often match.
                    block = QVBoxLayout()
                    block.setSpacing(6)
                    block.addWidget(label(self.nodes["place"]["text"].upper(), "location"))
                    block.addWidget(label(self.nodes["question"]["text"][2:], "trip"))
                    block.addWidget(label(self.nodes["advice"]["text"], "overview"))
                    box.addLayout(block)
                elif child == "itinerary":
                    box.addWidget(self.tabs(self.nodes[child]), 1)
                elif child == "hero":
                    photo = Photo(self.nodes["cover"], self.assets, 265, shade=True)
                    layout = QVBoxLayout(photo)
                    layout.setContentsMargins(28, 26, 28, 26)
                    layout.setSpacing(8)
                    layout.addStretch()
                    layout.addWidget(label(self.nodes["place"]["text"].upper(), "eyebrow"))
                    layout.addWidget(label(self.nodes["question"]["text"][2:], "question"))
                    layout.addWidget(label(self.nodes["advice"]["text"], "advice"))
                    box.addWidget(photo, 5)
                else:
                    box.addWidget(self.widget(child))
            return page
        if key.startswith("step"):
            image, caption = self.nodes[key]["children"]
            card = Photo(self.nodes[image], self.assets, 255, shade=True)
            card.setSizePolicy(QSizePolicy.Ignored, QSizePolicy.Expanding)
            tab = next(t for t in self.nodes["itinerary"]["tabs"] if t["child"] == key)
            box = QVBoxLayout(card)
            box.setContentsMargins(26, 22, 26, 22)
            box.addStretch()
            box.addWidget(label(tab["title"], "stop"))
            box.addWidget(label(self.nodes[caption]["text"], "advice"))
            return card
        return super().widget(key)

    def option(self, key):
        group = self.nodes[self.nodes[key]["child"]]
        image, caption, action = group["children"]
        node = self.nodes[action]
        title = self.nodes[node["child"]]["text"]
        detail = self.nodes[caption]["text"]
        button = QPushButton()
        button.setObjectName("pick")
        button.setAccessibleName(f"{title}, {detail}")
        button.setAutoDefault(False)
        button.setCursor(Qt.PointingHandCursor)
        button.setSizePolicy(QSizePolicy.Ignored, QSizePolicy.Expanding)
        button.clicked.connect(lambda: self.submit(node))
        card = Photo(self.nodes[image], self.assets, 194, shade=True)
        card.setAttribute(Qt.WA_TransparentForMouseEvents)
        frame = QVBoxLayout(button)
        frame.setContentsMargins(3, 3, 3, 3)
        frame.addWidget(card)
        box = QVBoxLayout(card)
        box.setContentsMargins(18, 14, 18, 18)
        box.setSpacing(5)
        mark = QLabel()
        mark.setAlignment(Qt.AlignCenter)
        mark.setObjectName("arrow")
        mark.setFixedSize(30, 30)
        mark.setPixmap(glyph("send").pixmap(18, 18))
        box.addWidget(mark, 0, Qt.AlignRight)
        box.addStretch()
        box.addWidget(label(title, "destination"))
        box.addWidget(label(detail, "hint"))
        return button

    def render(self, result):
        if not self.isVisible():
            return
        self.waiting.stop()
        self.revision = result["revision"]
        super().render(result)
        self.area.verticalScrollBar().setValue(0)
        self.composer.setEnabled(True)
        self.field.clear()
        self.field.setAccessibleName(self.nodes[f"answer{self.revision}"]["label"])
        self.send.setAccessibleName(self.nodes["send:caption"]["text"])
        self.send.setEnabled(False)
        self.field.setPlaceholderText(
            "Par exemple, j’aimerais partir à Rome…"
            if self.revision == 1
            else "Précise une envie ou modifie ton voyage…"
            if "itinerary" in self.nodes
            else "Ta réponse…"
        )
        self.field.setFocus()
        self.hint()
        effect = QGraphicsOpacityEffect(self.area.widget())
        self.area.widget().setGraphicsEffect(effect)
        self.fade = QPropertyAnimation(effect, b"opacity", effect)
        self.fade.setDuration(260)
        self.fade.setStartValue(0.45)
        self.fade.setEndValue(1.0)
        self.fade.setEasingCurve(QEasingCurve.OutCubic)
        self.fade.start()
        if "itinerary" in self.nodes:
            self.hands_free.setChecked(False)
        if self.read_aloud:
            self.narrate()

    def hint(self):
        self.status.setText("Clique sur le micro pour parler, ou écris ta réponse.")

    def send_text(self):
        text = self.field.text().strip()
        if text and self.composer.isEnabled():
            self.data[f"answer{self.revision}"] = text
            self.submit(self.nodes["send"])

    def progress(self):
        self.dots = self.dots % 3 + 1
        self.status.setText("Je prépare la suite de ton voyage" + "." * self.dots)

    def submit(self, node):
        if not self.area.isEnabled():
            return
        self.stop_voice()
        self.composer.setEnabled(False)
        self.dots = 0
        self.progress()
        self.waiting.start()
        if node["id"] != "send":
            self.field.setText(self.nodes[node["child"]]["text"])
        super().submit(node)

    def resizeEvent(self, event):
        super().resizeEvent(event)
        self.signature.setVisible(self.width() >= 540)
        self.update_sound()

    def update_sound(self):
        self.sound.setIcon(glyph("sound" if self.read_aloud else "mute"))
        description = "Voix activée" if self.read_aloud else "Activer la voix"
        self.sound.setAccessibleName(description)
        self.sound.setToolTip(description)
        self.sound.setText(f"  {description}" if self.width() >= 500 else "")

    def narrate(self):
        title = self.nodes["question"]["text"][2:]
        tip = self.nodes["advice"]["text"]
        if self.revision == 1:
            text = f"Bienvenue ! Comment puis-je t’aider à préparer ton voyage ? {title}"
        elif "itinerary" in self.nodes:
            text = f"{title}. {tip}"
        else:
            text = f"{tip} {title}"
        self.voice.speak(text)

    def toggle_hands_free(self, enabled):
        if not enabled:
            self.stop_voice()
            self.hint()
            return
        self.read_aloud = True
        self.update_sound()
        if self.voice.player.state() == QProcess.NotRunning:
            self.resume_listening(self.revision)
        else:
            self.status.setText("Le micro s’ouvrira après la question.")

    def after_speech(self, code, _status):
        if code and _status == QProcess.NormalExit:
            self.hands_free.setChecked(False)
            self.status.setText("Lecture vocale indisponible. Tu peux utiliser le micro ou écrire.")
        if code == 0 and self.hands_free.isChecked():
            revision = self.revision
            QTimer.singleShot(300, self, lambda: self.resume_listening(revision))

    def resume_listening(self, revision):
        if (
            self.hands_free.isChecked()
            and self.isActiveWindow()
            and revision == self.revision
            and self.composer.isEnabled()
            and not self.recording
            and self.voice.player.state() == QProcess.NotRunning
        ):
            self.mic.click()

    def changeEvent(self, event):
        super().changeEvent(event)
        if event.type() == QEvent.ActivationChange and not self.isActiveWindow():
            self.hands_free.setChecked(False)
            if self.recording:
                self.recording.cancel()

    def toggle_sound(self):
        if self.hands_free.isChecked():
            self.hands_free.setChecked(False)
            self.stop_voice()
        self.read_aloud = not self.read_aloud
        self.update_sound()
        if self.read_aloud and not self.recording and self.composer.isEnabled():
            self.narrate()
        else:
            self.voice.silence()

    def stop_voice(self):
        self.voice.silence()
        if self.recording:
            self.recording.cancel()

    def toggle_mic(self):
        self.voice.silence()
        if self.recording:
            self.hands_free.setChecked(False)
            self.recording.cancel()
        else:
            self.recording = asyncio.create_task(self.dictate())
            self.recording.add_done_callback(self.recording_done)

    def recording_done(self, task):
        # A second click can cancel a task before it has entered dictate().
        if self.recording is task:
            self.recording = None
            self.mic.setChecked(False)

    async def dictate(self):
        self.mic.setIcon(glyph("cancel"))
        self.status.setText("Je t’écoute… Fais une pause pour envoyer ou clique pour annuler.")
        self.meter.show()
        self.field.setEnabled(False)
        placeholder = self.field.placeholderText()
        self.field.setPlaceholderText("Je t’écoute…")
        self.send.setEnabled(False)
        text = ""
        try:
            text = await self.voice.listen(level=self.meter.push)
            if not text:
                self.status.setText("Je n’ai pas compris. Réessaie ou écris ta réponse.")
        except asyncio.CancelledError:
            if self.composer.isEnabled():
                self.hint()
        except TimeoutError:
            self.status.setText("Écoute terminée. Clique pour réessayer.")
        except Exception as error:
            print(error, file=sys.stderr)
            self.status.setText("Micro ou modèle vocal indisponible. Tu peux écrire ta réponse.")
        finally:
            if not text and self.composer.isEnabled():
                self.hands_free.setChecked(False)
            self.recording = None
            self.mic.setChecked(False)
            self.mic.setIcon(glyph("mic"))
            self.meter.hide()
            self.field.setPlaceholderText(placeholder)
            self.field.setEnabled(True)
            self.send.setEnabled(bool(self.field.text().strip()))
        if text and self.isVisible() and self.composer.isEnabled():
            self.field.setText(text)
            self.send_text()
