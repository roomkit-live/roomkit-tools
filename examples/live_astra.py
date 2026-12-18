"""Full-screen Mac demo. Cohere hears the microphone locally, RoomKit runs the agent."""

import asyncio
import os
import time
from contextlib import AsyncExitStack, aclosing
from pathlib import Path

from live_browser import Refused
from live_desktop import MOUSE, SCREEN_PROMPT, WRITES
from live_orders import STOP
from live_preview import EarlyPlanning
from live_views import DisplayObservations
from roomkit import (
    Agent,
    ChannelCategory,
    HookExecution,
    HookTrigger,
    InboundMessage,
    ObservationPolicy,
    TextContent,
    WebSocketChannel,
)
from roomkit.local_models import ModelNotDownloadedError
from roomkit.providers.ai import (
    AITool,
    StreamDone,
    StreamTextDelta,
    StreamToolCall,
)
from roomkit.providers.openai import OpenAIAIProvider, OpenAIConfig
from roomkit.voice import AudioFrame, SpeechGate
from roomkit.voice.pipeline.vad import SherpaOnnxVADConfig, SherpaOnnxVADProvider, VADEventType
from roomkit_tools import CursorStatus

VAD_SILENCE_MS = 420
PREVIEW_SILENCE_MS = 80
COHERE = "mlx-community/cohere-transcribe-2.0-6bit"
REVISION = "5084d9c8cb806833dbd92568fb333dfb12a4c49a"


def local_stt():
    from huggingface_hub import hf_hub_download
    from huggingface_hub.errors import LocalEntryNotFoundError
    from roomkit_providers.stt.mlx_audio import MLXAudioSTTProvider

    # Keep the venv symlink. Resolving it would launch Python without MLX.
    assistant = Path.home() / "Library/Application Support/roomkit assistant"
    default = assistant / "runtimes/mlx-audio-0.6.12/bin/python"
    python = Path(os.environ.get("ROOMKIT_MLX_AUDIO_PYTHON", default)).expanduser()
    if not python.is_absolute() or not python.is_file() or not os.access(python, os.X_OK):
        raise Refused("Set ROOMKIT_MLX_AUDIO_PYTHON to a Python with mlx-audio==0.6.12.")
    try:
        # RoomKit Assistant caches the runtime files without the model card.
        weights = hf_hub_download(
            COHERE, "model.safetensors", revision=REVISION, local_files_only=True
        )
    except LocalEntryNotFoundError as exc:
        raise Refused(
            f"Download Cohere first. Run hf download {COHERE} --revision {REVISION}"
        ) from exc
    return MLXAudioSTTProvider(Path(weights).parent, python, language="fr")


class Astra(OpenAIAIProvider):
    """Relay stream events to the desktop while the agent owns its observations."""

    def __init__(self, chat, model, effort, *, transport=None, vision=None):
        super().__init__(
            OpenAIConfig(
                api_key=os.environ["OPENAI_API_KEY"],
                model=model,
                api="responses",
                reasoning_effort=effort,
                # One writer at a time. A click can carry locally verified follow-ups.
                extra_body={"parallel_tool_calls": False},
            ),
            transport=transport,
        )
        self.chat = chat
        self.generations = 0
        self.early = EarlyPlanning()
        self.views = DisplayObservations(vision)
        self.gate = SpeechGate()
        self.segment = 0
        chat.desktop.views = self.views
        chat.desktop.send_image = self.observe
        for tool in chat.tools:
            if tool["name"] in MOUSE:
                tool["parameters"]["properties"]["target"] = {
                    "type": "string",
                    "description": "Current visual id, e.g. 42.1. Omit other selectors.",
                }
            if tool["name"] in {"computer_click_mouse", "computer_double_click_mouse"}:
                tool["parameters"]["properties"]["then"] = {
                    "type": "array",
                    "description": (
                        "For a known path, include the next 1-8 clicks in this app now. "
                        "Each waits for an exact unique label on a fresh screen. "
                        "Never guess an unknown filename. Omit for a single gesture."
                    ),
                    "minItems": 1,
                    "maxItems": 8,
                    "items": {
                        "type": "object",
                        "properties": {
                            "label": {"type": "string"},
                            "clicks": {"type": "integer", "enum": [1, 2]},
                        },
                        "required": ["label", "clicks"],
                        "additionalProperties": False,
                    },
                }

    async def observe(self, jpeg, prompt, *, display=False, size=None):
        await self.views.prepare(
            jpeg, prompt, display=display, size=size, mouse=self.chat.desktop.mouse
        )

    def same_request(self, preview, final):
        # Compare what this pinned Responses provider sends, including its
        # normalization of tool results and the model's effective effort.
        return self._responses_body(preview) == self._responses_body(final)

    async def anticipate(self, turn, text):
        view = await self.views.observe(None)
        if self.early.begin(
            turn, self.generations + 1, text, view, super().generate_structured_stream
        ):
            self.generations += 1

    async def close(self):
        self.gate.stop()
        await self.early.discard()
        await self.views.close()
        await super().close()

    async def handle(self, name, args):
        result = await self.chat.handle(name, args)
        # RoomKit reads steering messages at the end of a tool round.
        # Keep that round open while a spoken correction is being decoded.
        await self.gate.wait(None)
        return result

    async def generate_structured_stream(self, context):
        chat = self.chat
        # A speech onset pauses dispatch. Only a non-empty transcript changes
        # the instructions a generation was based on.
        revision = self.gate.revision
        if chat.final.is_set():
            # A new turn can start directly when no running loop took the message.
            self.gate.resume(self.segment)
        await self.gate.wait(None)
        if chat.stopped.is_set() or not chat.final.is_set():
            raise asyncio.CancelledError
        chat.reply = ""
        start = time.monotonic()
        answer = []
        self.early.history = None
        events = self.early.events(self, context, super().generate_structured_stream)
        async with aclosing(events) as stream:
            async for event in stream:
                current = await self.gate.wait(revision)
                if chat.stopped.is_set():
                    raise asyncio.CancelledError
                if not current:
                    # RoomKit must finish this round and read the new message.
                    # Don't display its stale answer or arm its tool calls.
                    if isinstance(event, StreamDone):
                        print("Astra · superseded by new instructions", flush=True)
                    yield event
                    continue
                if isinstance(event, StreamToolCall):
                    chat.received(None, event.id, event.name, event.arguments)
                elif isinstance(event, StreamTextDelta):
                    if chat.input_failed and chat.recovery:
                        # Do not display or commit a speculative success after a failed gesture.
                        continue
                    answer.append(event.text)
                    chat.hear(None, event.text, "assistant", False)
                elif isinstance(event, StreamDone):
                    if chat.input_failed and chat.recovery:
                        # Provider replay must agree with the text the room actually stored.
                        metadata = dict(event.metadata)
                        metadata.pop("openai.responses.output", None)
                        event = event.model_copy(update={"metadata": metadata})
                        if event.finish_reason == "stop":
                            answer = [chat.recovery]
                            yield StreamTextDelta(text=chat.recovery)
                    elapsed = (time.monotonic() - start) * 1000
                    counters = " ".join(
                        f"{key}={value}"
                        for key, value in event.usage.items()
                        if key in {"input_tokens", "output_tokens", "cache_read_input_tokens"}
                    )
                    print(
                        f"Astra · {event.finish_reason} · {elapsed:.0f} ms"
                        f" · request {self.generations} {counters}".rstrip(),
                        flush=True,
                    )
                    if event.finish_reason == "stop":
                        self.early.remember(context, "".join(answer))
                        chat.hear(None, "", "assistant", True)
                yield event


async def attach_agent(kit, chat, planner):
    # A text channel keeps raw microphone data out of the room and its model history.
    kit.register_channel(WebSocketChannel("commands"))
    operator = Agent(
        "operator",
        provider=planner,
        observations=ObservationPolicy(planner.views.observe, frozenset(WRITES)),
        system_prompt=SCREEN_PROMPT + '\nUtilise target="42.1" pour [42.1] dans la dernière vue.'
        " Regroupe les clics connus dans le même appel avec then."
        ' Pour Finder puis Documents puis RBC, passe dock_app="Finder",'
        ' then=[{"label":"Documents","clicks":1},{"label":"RBC","clicks":2}].'
        " Chaque geste attend sa cible sur le nouvel écran. Si le nom exact est"
        " inconnu, observe le résultat avant de choisir la suite."
        " Si sequence_stopped apparaît, la tâche est inachevée. Reprends l’étape manquante"
        " sur la dernière image. Ne déduis jamais un succès d’un geste envoyé."
        " Dans Calculatrice, clique les touches en un seul appel. Utilise label pour la"
        " première touche puis then pour chaque chiffre ou symbole (+, −, ×, ÷, =) dans"
        " l’ordre, répétitions incluses. Lis le résultat affiché."
        " Pour sélectionner plusieurs fichiers contigus, clique sur le premier puis utilise"
        " Maj+flèche avec repeat pour les suivants. Vérifie le nombre sélectionné."
        " La dernière image après un geste sert déjà de vérification. Si elle montre"
        " le résultat, réponds directement. Redemande une image seulement si nécessaire."
        " Pour défiler, utilise computer_scroll sur la zone visible."
        " Cherche le nom localisé de l’app si nécessaire, par exemple Calculatrice pour calculette."
        " Une touche ambiguë ou absente des libellés peut être ciblée au centre en pixels."
        + (
            "\nLa transcription peut déformer un nom. Si la cible est claire,"
            " utilise le libellé exact visible à l’écran."
            "\nEnchaîne les étapes jusqu’au résultat demandé. Après chaque geste,"
            " regarde le nouvel écran et poursuis sans attendre une autre consigne."
            " Une précision en cours de route complète la demande en cours."
            " Une correction remplace les étapes concernées. Ne refais pas les étapes"
            " déjà accomplies. Vérifie le résultat avant de répondre."
        ),
        identity_in_prompt=False,
        auto_greet=False,
        tools=[AITool(**tool) for tool in chat.tools],
        tool_handler=planner.handle,
        tool_search=False,
        tool_timeout_seconds=40,
        steer_room_turns=True,
    )
    planner.early.prompt = operator.system_prompt
    # The pinned RoomKit agent also declares its paged tool-result reader.
    if hasattr(operator, "_eviction"):
        planner.early.tools = operator._eviction.with_reread_tool(operator.extra_tools)
    kit.register_channel(operator)

    @kit.hook(HookTrigger.ON_AI_RESPONSE, execution=HookExecution.ASYNC)
    async def report_turn(event, _context):
        if event.room_id != "live" or event.channel_id != "operator":
            return
        # A completed turn does not certify the application's resulting state.
        print(
            f"Turn · {event.loop_end_reason} · tools {event.tool_calls_count}"
            f" · rounds {event.round_count} · {event.latency_ms} ms",
            flush=True,
        )
        if chat.browser.cursor and not chat.hearing and not chat.stopped.is_set():
            status = (
                CursorStatus.Completed
                if event.loop_end_reason == "completed"
                else CursorStatus.Interrupted
            )
            chat.browser.cursor.update(status)

    await kit.create_room(room_id="live")
    await kit.attach_channel("live", "commands")
    await kit.attach_channel("live", "operator", category=ChannelCategory.INTELLIGENCE)


class LocalTurns:
    def __init__(self, kit, chat, planner, stt, vad, *, preview_vad=None):
        self.kit = kit
        self.chat = chat
        self.planner = planner
        self.stt = stt
        self.vad = vad
        self.preview_vad = preview_vad
        self.preview = None
        self.preview_turn = None
        self.paused_reply = None
        self.held_frame = None
        self.tasks = set()
        self.transcribing = asyncio.Lock()
        self.segments = []

    def hold_first_frame(self):
        """While Astra is thinking, a VAD onset may still turn out to be noise."""
        chat = self.chat
        if not (self.tasks and not chat.tool and chat.screen_task and chat.screen_task.done()):
            return None
        desktop = chat.desktop
        if desktop.screen_size is None:
            return None
        try:
            frame = desktop.screen.frame()
        except (OSError, Refused):
            return None
        if frame[1:] == desktop.screen_size[1:]:
            return frame
        return None

    def audio(self, session, frame):
        chat = self.chat
        if chat.stopped.is_set():
            return
        event = self.vad.process(frame, session.id)
        if self.preview_vad is not None:
            early = self.preview_vad.process(frame, session.id)
            if (
                early
                and early.type == VADEventType.SPEECH_END
                and early.audio_bytes
                and not event
                and chat.hearing
                and not self.tasks
                and not self.segments
                and self.preview_turn != chat.browser.turn
            ):
                self.preview_turn = chat.browser.turn
                self.preview = asyncio.create_task(
                    self.anticipate(self.preview_turn, early.audio_bytes)
                )
        if not event:
            return
        if event.type == VADEventType.SPEECH_START:
            self.planner.segment = self.planner.gate.begin()
            # Pause dispatch immediately, but don't invalidate the model's
            # target IDs until we know there really is another instruction.
            self.held_frame = self.hold_first_frame()
            if self.held_frame is None:
                self.planner.views.clear()
            print("TEN-VAD · speech start", flush=True)
            if self.tasks and self.paused_reply is None:
                self.paused_reply = (chat.reply, chat.input_failed, chat.recovery)
            chat.speech_start(session, capture=self.held_frame is None)
        elif event.type == VADEventType.SPEECH_END and chat.hearing:
            print("TEN-VAD · speech end", flush=True)
            chat.speech_end(session)
            task = asyncio.create_task(self.respond(chat.browser.turn, event.audio_bytes))
            self.tasks.add(task)
            task.add_done_callback(self.tasks.discard)

    async def anticipate(self, turn, pcm):
        try:
            async with self.transcribing:
                if turn != self.chat.browser.turn or not self.chat.hearing:
                    return
                result = await self.stt.transcribe(AudioFrame(pcm, sample_rate=16_000))
            text = result.text.strip()
            if (
                not text
                or STOP.match(text)
                or not self.chat.screen_task
                or not self.chat.screen_task.done()
            ):
                return
            if (
                turn == self.chat.browser.turn
                and self.chat.hearing
                and not self.chat.stopped.is_set()
            ):
                await self.planner.anticipate(turn, text)
        except Exception as exc:
            print(f"Preview · skipped · {type(exc).__name__}", flush=True)

    def cancel_others(self):
        for task in self.tasks:
            if task is not asyncio.current_task():
                task.cancel()

    async def transcribe(self, turn, pcm):
        chat = self.chat
        # Cohere can still be decoding the previous phrase when the next
        # one begins. Keep both in microphone order, using the latest frame.
        async with self.transcribing:
            start = time.monotonic()
            result = await self.stt.transcribe(AudioFrame(pcm, sample_rate=16_000))
            print(f"Cohere · local · {(time.monotonic() - start) * 1000:.0f} ms", flush=True)
            text = result.text.strip()
            if STOP.match(text):
                self.planner.gate.stop()
                chat.hear(None, text, "user", True)
                self.cancel_others()
                return
            if text:
                self.segments.append(text)
            if turn != chat.browser.turn or chat.stopped.is_set():
                return
            held, self.held_frame = self.held_frame, None
            if held is not None:
                if self.segments:
                    chat.screen_task = asyncio.create_task(
                        chat.desktop.share_screen(turn, "speech", frame=held)
                    )
                else:
                    # Same display dimensions. The original IDs still go through
                    # live Dock/pixel checks and a native hit test before input.
                    chat.desktop.screen_size = (turn, *held[1:])
            await asyncio.shield(chat.screen_task)
            if turn != chat.browser.turn or chat.stopped.is_set():
                return
            if not self.segments:
                print("Cohere · empty transcript · ignored", flush=True)
                if len(self.tasks) > 1:
                    if self.paused_reply is not None:
                        chat.reply, chat.input_failed, chat.recovery = self.paused_reply
                    chat.final.set()
                self.paused_reply = None
                return
            self.paused_reply = None
            text = " ".join(self.segments)
            self.segments.clear()
            if not self.planner.gate.commit(self.planner.segment, text):
                return
            chat.hear(None, text, "user", True)
            return text

    async def respond(self, turn, pcm):
        chat = self.chat
        stage = "Cohere"
        try:
            text = await self.transcribe(turn, pcm)
            if not text or chat.stopped.is_set():
                return
            stage = "Astra"
            message = InboundMessage(
                channel_id="commands", sender_id="user", content=TextContent(body=text)
            )
            response = await self.kit.process_inbound(message, room_id="live")
            if response.error:
                raise response.error
        except Exception as exc:
            if stage == "Cohere":
                # A failed transcription might have been a stop request.
                self.segments.clear()
                self.cancel_others()
            if not chat.stopped.is_set():
                # Provider exceptions can include the request body.
                code = getattr(exc, "status_code", None)
                detail = f"HTTP {code}" if isinstance(code, int) else type(exc).__name__
                print(f"{stage} · error · {detail}", flush=True)
                chat.caption(f"{stage} indisponible.")
        finally:
            await self.planner.early.discard(turn)
            # A steered message returns as soon as RoomKit accepts it. The
            # original task still owns the agent, cursor and pending image.
            if turn == chat.browser.turn:
                self.planner.gate.resume(self.planner.segment)
            self.tasks.discard(asyncio.current_task())
            if not self.tasks and not chat.hearing:
                self.held_frame = None
                chat.pending.clear()
                chat.response_end(None)
                self.planner.views.clear()

    async def close(self):
        self.held_frame = None
        self.chat.stop()
        await self.planner.early.discard()
        if self.preview:
            self.preview.cancel()
            await asyncio.gather(self.preview, return_exceptions=True)
        for task in self.tasks:
            task.cancel()
        await asyncio.gather(*self.tasks, return_exceptions=True)
        if self.chat.screen_task:
            await asyncio.gather(self.chat.screen_task, return_exceptions=True)


async def listen(kit, chat, transport, model, effort, *, anticipate=True):
    cursor = chat.browser.cursor
    async with AsyncExitStack() as stack:
        stack.push_async_callback(transport.close)
        try:
            vad = SherpaOnnxVADProvider(
                SherpaOnnxVADConfig.from_local_model("ten-vad", silence_threshold_ms=VAD_SILENCE_MS)
            )
            stack.callback(vad.close)
            preview_vad = None
            if anticipate:
                preview_vad = SherpaOnnxVADProvider(
                    SherpaOnnxVADConfig.from_local_model(
                        "ten-vad", silence_threshold_ms=PREVIEW_SILENCE_MS
                    )
                )
                stack.callback(preview_vad.close)
            stt = local_stt()
            stack.push_async_callback(stt.close)
            print("Loading Cohere Transcribe 2.0 2B · local · fr", flush=True)
            await stt.warmup()
        except ModelNotDownloadedError as exc:
            raise Refused(str(exc)) from exc
        except ImportError as exc:
            raise Refused(
                "Run ./examples/roomkit_astra.sh for the local STT dependencies."
            ) from exc
        except Refused:
            raise
        except Exception as exc:
            raise Refused(
                f"Local STT unavailable ({type(exc).__name__}). Check MLX and the Cohere model."
            ) from exc
        from roomkit_providers.vision import AppleVisionOCR

        vision = AppleVisionOCR()
        try:
            await vision.warmup()
        except Exception as exc:
            await vision.close()
            print(f"OCR unavailable ({type(exc).__name__}) · screen only", flush=True)
            vision = None
        planner = Astra(chat, model, effort, vision=vision)
        stack.push_async_callback(planner.close)
        await attach_agent(kit, chat, planner)
        turns = LocalTurns(kit, chat, planner, stt, vad, preview_vad=preview_vad)
        stack.push_async_callback(turns.close)
        if chat.stopped.is_set():
            return
        transport.on_audio_received(turns.audio)
        session = await transport.connect("live", "local", "commands")
        await transport.start_listening(session)
        echo = "WebRTC AEC3" if transport.feeds_aec_reference else "AEC off"
        if anticipate:
            print(
                f"Early planning · TEN-VAD {PREVIEW_SILENCE_MS} ms "
                "· provisional text + screen to Astra",
                flush=True,
            )
        print(
            f"Listening · Mac desktop · FULL SCREEN · {model} ({effort}) · Cohere local · "
            f"TEN-VAD ({VAD_SILENCE_MS} ms silence) · {echo} · silent captions · Ctrl+C to stop",
            flush=True,
        )
        while not chat.stopped.is_set():
            cursor.check()
            chat.desktop.screen.check()
            if turns.transcribing.locked() and not chat.hearing:
                cursor.update(CursorStatus.Transcribing)
            elif chat.screen_task and not chat.screen_task.done() and not chat.hearing:
                cursor.update(CursorStatus.Observing)
            else:
                cursor.state = chat.status(False)
            await asyncio.sleep(0.06)
        cursor.state = "stopped"
