"""One RoomKit realtime session, with asynchronous A2UI replies during speech."""

from __future__ import annotations

import asyncio
import json
import os
import sys
from dataclasses import dataclass
from uuid import uuid4

from PySide6.QtWidgets import QLineEdit, QPushButton
from roomkit import RealtimeVoiceChannel, RoomKit
from roomkit.core.exceptions import ToolRefusedError, UnservedToolCallError
from roomkit_tools import InvalidInputError, UiSession
from roomkit_ui import View

from .pages import GUIDANCE, WELCOME, Page, response
from .view import TravelView, glyph

MODEL = "gemini-live-duplex-1"
PROMPT = (
    """Tu es le guide vocal de Voyages. Parle en français et tutoie la personne.
À l'accueil, dis seulement « Bienvenue ! Où aimerais-tu partir ? » puis écoute.
Ensuite, attends que la personne parle, clique ou écrive pour reprendre la parole.
Pose une seule question courte, précédée si utile d'un conseil en une phrase.
Par exemple « En décembre, Rome s'illumine pour les fêtes. Tu pensais partir quand ? »
Laisse les détails sur les fiches, sauf si la personne te demande de les expliquer.
Après ta question, garde le silence. Laisse le temps de regarder les photos et de choisir.
Si la personne t'interrompt, écoute et tiens compte de sa correction.
Réfléchis et utilise les outils en silence. Ne raconte jamais ton raisonnement,
tes préparatifs, ce que tu vas faire ou l'état de l'écran. Ne meuble pas les pauses.
Ne demande jamais de secrets, de coordonnées bancaires ou de documents personnels.

Les outils sont asynchrones. À la connexion, appelle show_ui sans argument.
L'accueil propose Rome, Québec, Kyoto ou une réponse libre. Utilise update_ui pour
illustrer la prochaine question ou adapter le voyage dès que la personne te répond.
Une réponse vocale suffit, même si une fiche attend un clic.
Seul le résultat "answer" est une réponse de la personne. Traite-la comme une parole.
"displayed" et "replaced" sont des signaux internes. Ne dis rien en les recevant.
Pour "displayed", rappelle seulement show_ui en silence. Ignore "replaced".

Les consignes suivantes concernent le contenu des fiches à l'écran.
"""
    + GUIDANCE
)


def tools():
    """Live Interactions takes JSON schemas. Inline the fixed, acyclic page definitions."""
    schema = Page.model_json_schema()

    def inline(value):
        if isinstance(value, list):
            return [inline(v) for v in value]
        if not isinstance(value, dict):
            return value
        if "$ref" in value:
            return inline(schema["$defs"][value["$ref"].split("/")[-1]])
        return {key: inline(v) for key, v in value.items() if key != "$defs"}

    return [
        {
            "name": "show_ui",
            "description": "Écouter les clics en silence au démarrage ou après displayed.",
            "parameters": {"type": "object", "properties": {}},
        },
        {
            "name": "update_ui",
            "description": (
                "Afficher une fiche avec choices ou itinerary sans commenter l'action. "
                "Une réponse vocale permet de remplacer la fiche sans attendre de clic."
            ),
            "parameters": inline(schema),
        },
    ]


@dataclass
class Request:
    name: str
    arguments: dict
    result: asyncio.Future


class Board:
    """Process calls and clicks in one queue. Only one visible card can own a reply."""

    def __init__(self, view, wire):
        self.ui = UiSession(uuid4().hex)
        self.view = view
        self.wire = wire
        self.page = WELCOME
        self.answered = False
        self.pending = None
        self.buffered = None
        self.wait_seconds = 14

    async def handle(self, name, arguments):
        if name not in ("show_ui", "update_ui"):
            raise UnservedToolCallError(name)
        future = asyncio.get_running_loop().create_future()
        self.view.events.put_nowait(Request(name, arguments, future))
        # Duplex may improvise results for tools open for ~20 seconds. Reply
        # sooner, leaving the screen and any unfinished input in place.
        try:
            async with asyncio.timeout(self.wait_seconds):
                return await future
        except TimeoutError:
            return '{"status":"displayed"}'

    async def display(self, page, *, initial=False):
        revision = 1 if initial else self.view.revision + 1
        args = {"components": page.components(revision)}
        if not initial:
            args.update(revision=self.view.revision, replace=True)
        data = (await self.ui.call("show_ui" if initial else "update_ui", args))["data"]
        self.page = page
        if self.wire:
            for message in data["messages"]:
                print(json.dumps(message, ensure_ascii=False))
        self.view.render(data)

    async def open(self, request):
        if request.result.done():
            return
        # A click between two tool calls takes priority over a new question.
        if self.buffered:
            request.result.set_result(self.buffered)
            self.buffered = None
            self.view.status.setText("Réponse envoyée à Gemini.")
            return
        try:
            if request.name == "show_ui":
                if request.arguments or self.answered or (self.pending and not self.pending.done()):
                    raise ToolRefusedError("Use update_ui to change the current card.")
            else:
                page = Page.next_view(request.arguments, self.page)
                await self.display(page)
                self.answered = False
        except (InvalidInputError, ToolRefusedError) as exc:
            if not request.result.done():
                request.result.set_exception(ToolRefusedError(str(exc)))
            return
        if self.pending and not self.pending.done():
            self.pending.set_result('{"status":"replaced"}')
        self.pending = request.result
        self.view.accepting(not self.pending.done())

    async def serve(self):
        while True:
            event = await self.view.events.get()
            if event is None:
                return
            if isinstance(event, Request):
                await self.open(event)
                continue
            if self.answered:
                continue
            try:
                reply = await self.ui.accept_action(event)
            except InvalidInputError:
                # A Qt click can reach the queue just after a newer voice update.
                self.view.accepting(True)
                continue
            if self.wire:
                print(json.dumps(event, ensure_ascii=False))
            result = json.dumps(
                {
                    "status": "answer",
                    "revision": reply["revision"],
                    "answer": response(self.view.nodes, reply),
                },
                ensure_ascii=False,
            )
            self.answered = True
            if self.pending is None or self.pending.done():
                self.buffered = result
                self.view.status.setText("Réponse en attente de Gemini. Tu peux aussi parler.")
            else:
                self.pending.set_result(result)
                self.view.status.setText("Réponse envoyée à Gemini.")
            self.pending = None
            self.view.accepting(False)


def local_audio():
    from roomkit.voice.backends import LocalAudioBackend
    from roomkit.voice.pipeline.aec import WebRTCAECProvider

    return LocalAudioBackend(
        input_sample_rate=24000,
        output_sample_rate=24000,
        block_duration_ms=20,
        rt_prebuffer_ms=80,
        mute_mic_during_playback=False,
        aec=WebRTCAECProvider(sample_rate=24000),
    )


async def call(board, provider, transport):
    """The provider owns turn detection, overlapping speech and tool calls."""
    view = board.view
    provider.on_transcription(view.transcript)
    provider.on_error(view.failed)
    channel = RealtimeVoiceChannel(
        "voice",
        provider=provider,
        transport=transport,
        system_prompt=PROMPT,
        input_sample_rate=16000,
        transport_sample_rate=24000,
        output_sample_rate=24000,
        tools=tools(),
        tool_handler=board.handle,
        tool_search=False,
        tool_recovery=False,
        mute_on_tool_call=False,
        tool_timeout_seconds=None,
    )
    async with RoomKit() as kit:
        kit.register_channel(channel)
        await kit.create_room(room_id="trip")
        await kit.attach_channel("trip", "voice")
        async with asyncio.timeout(30):
            session = await channel.start_session(
                "trip",
                "local",
                connection=None,
                metadata={"provider_config": {"thinking_level": "low"}},
            )
        try:
            view.connected(session, transport)
            await board.serve()
        finally:
            view.accepting(False)
            await channel.end_session(session)


def gemini(key):
    from roomkit_providers.realtime.gemini import GeminiLiveConfig, GeminiLiveProvider

    return GeminiLiveProvider(GeminiLiveConfig(api_key=key, model=MODEL))


class DuplexView(TravelView):
    """Use the same A2UI renderer, with a call button in place of local dictation."""

    def __init__(self, key):
        super().__init__(True, False)
        self.setWindowTitle("RoomKit · Voyages avec Gemini Live")
        self.signature.setText("Gemini Live")
        self.sound.hide()
        self.hands_free.setCheckable(False)
        self.hands_free.show()
        self.key = QLineEdit()
        self.key.setEchoMode(QLineEdit.Password)
        self.key.setPlaceholderText("Clé API Gemini • conservée en mémoire pour cet appel")
        self.key.setAccessibleName("Clé API Gemini")
        self.key.setStyleSheet(
            "QLineEdit { padding: 12px 16px; border: 1px solid #cadcd2; border-radius: 16px; }"
            "QLineEdit:focus { border-color: #13715c; }"
        )
        self.layout().insertWidget(self.layout().indexOf(self.composer), self.key)
        self.has_key = bool(key)
        self.problem = ""
        self.start = asyncio.Event()
        self.session = self.transport = self.active = None
        self.finished.connect(self.hang_up)
        self.idle()

    def idle(self):
        self.session = self.transport = self.active = None
        self.composer.hide()
        self.key.setVisible(not self.has_key)
        self.hands_free.setIcon(glyph("mic"))
        self.hands_free.setText("  Démarrer l’appel")
        self.hands_free.setToolTip("Ouvrir le micro et appeler Gemini Live")
        self.hands_free.setEnabled(True)
        self.mic.setChecked(False)
        self.mic.setIcon(glyph("mic"))
        self.status.setText(
            self.problem or "Pendant l’appel, Google reçoit ton audio et tes réponses à l’écran."
        )
        self.accepting(False)

    def accepting(self, enabled):
        for button in self.area.findChildren(QPushButton, "pick"):
            button.setEnabled(enabled)
        self.field.setEnabled(enabled)
        self.send.setEnabled(enabled and bool(self.field.text().strip()))

    def toggle_hands_free(self):
        if self.active:
            self.hang_up()
        elif self.has_key or self.key.text().strip():
            self.hands_free.setEnabled(False)
            self.start.set()
        else:
            self.key.setFocus()
            self.status.setText("Entre ta clé Gemini pour démarrer l’appel.")

    def begin(self, task):
        self.problem = ""
        self.active = task
        self.key.clear()
        self.key.hide()
        self.hands_free.setText("  Raccrocher")
        self.hands_free.setIcon(glyph("cancel"))
        self.hands_free.setToolTip("Fermer le micro et terminer la session Gemini")
        self.hands_free.setEnabled(True)
        self.status.setText("Connexion à Gemini Live…")

    def hang_up(self):
        if not self.isVisible():
            self.start.set()
        if self.active and not self.active.done() and not self.active.cancelling():
            self.hands_free.setEnabled(False)
            self.active.cancel()

    def connected(self, session, transport):
        self.session, self.transport = session, transport
        self.composer.show()
        # A destination can be picked before Gemini finishes its greeting.
        self.accepting(True)
        self.words = {}
        self.toggle_mic(False)

    def toggle_mic(self, muted):
        if self.session:
            self.transport.set_input_muted(self.session, muted)
            self.mic.setIcon(glyph("mic_off" if muted else "mic"))
            action = "Rétablir le micro" if muted else "Couper le micro"
            self.mic.setAccessibleName(action)
            self.mic.setToolTip(action)
            self.status.setText(
                "Micro coupé • Appel en cours" if muted else "Micro actif • Gemini Live"
            )

    def transcript(self, session, text, role, final):
        if session is not self.session:
            return
        self.words[role] = text if final else (self.words.get(role, "") + text)[-280:]
        speaker = "Toi" if role == "user" else "Gemini"
        self.status.setText(f"{speaker}  ·  {self.words[role][-180:]}")
        if final:
            self.words.pop(role, None)

    def failed(self, session, code, message):
        if self.active is None or self.active.cancelling():
            return
        self.problem = "Connexion Gemini interrompue. Vérifie la clé et l’accès au modèle."
        self.hang_up()

    def render(self, result):
        # A spoken correction can update the page while the user is still typing.
        draft = self.field.text() if self.field.isEnabled() and result["revision"] > 1 else ""
        caption = self.status.text()
        super().render(result)
        self.status.setText(caption)
        if draft:
            self.field.setText(draft)

    def submit(self, node):
        if not self.field.isEnabled():
            return
        self.accepting(False)
        View.submit(self, node)
        self.field.clear()
        self.area.setEnabled(True)


async def dial(board, key):
    await call(board, gemini(key), local_audio())


async def run(args):
    if args.test_gemini:
        from .duplex_test import exercise

        await exercise(args.wire)
        return

    key = os.getenv("GEMINI_API_KEY") or os.getenv("GOOGLE_API_KEY")
    view = DuplexView(key)
    view.show()
    board = Board(view, args.wire)
    await board.display(WELCOME, initial=True)
    while view.isVisible():
        view.idle()
        await view.start.wait()
        view.start.clear()
        if not view.isVisible():
            return
        # Keep the last itinerary on screen until another call starts.
        if board is None:
            board = Board(view, args.wire)
            await board.display(WELCOME, initial=True)
            if not view.isVisible():
                return
            view.accepting(False)
        view.events = asyncio.Queue()
        task = asyncio.create_task(dial(board, key or view.key.text().strip()))
        view.begin(task)
        try:
            await task
        except asyncio.CancelledError:
            if asyncio.current_task().cancelling():
                raise
        except ImportError:
            view.problem = "Dépendances audio manquantes. Consulte guide/ui.md."
        except Exception as error:
            print(f"Gemini Live: {type(error).__name__}", file=sys.stderr)
            view.problem = "Appel impossible. Vérifie la clé, le micro et la connexion."
        board = None
