"""Full-screen Mac demo. Cohere hears the microphone locally, RoomKit runs the agent."""

import asyncio
import base64
import os
import time
from contextlib import AsyncExitStack, aclosing
from pathlib import Path

from live_browser import Refused
from live_desktop import SCREEN_PROMPT
from roomkit import Agent, ChannelCategory, InboundMessage, TextContent, WebSocketChannel
from roomkit.local_models import ModelNotDownloadedError
from roomkit.providers.ai import (
    AIImagePart,
    AIMessage,
    AITextPart,
    AITool,
    StreamDone,
    StreamTextDelta,
    StreamToolCall,
)
from roomkit.providers.openai import OpenAIAIProvider, OpenAIConfig
from roomkit.voice import AudioFrame
from roomkit.voice.pipeline.vad import SherpaOnnxVADConfig, SherpaOnnxVADProvider, VADEventType

VAD_SILENCE_MS = 420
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
    """Attach the latest observation to this request only, outside the room history."""

    def __init__(self, chat, model, effort, *, transport=None):
        super().__init__(
            OpenAIConfig(
                api_key=os.environ["OPENAI_API_KEY"],
                model=model,
                api="responses",
                reasoning_effort=effort,
                # Each new gesture needs to see the result of the previous one.
                extra_body={"parallel_tool_calls": False},
            ),
            transport=transport,
        )
        self.chat = chat
        self.image = None
        chat.desktop.send_image = self.observe

    async def observe(self, jpeg, prompt, *, display=False):
        uri = "data:image/jpeg;base64," + base64.b64encode(jpeg).decode("ascii")
        self.image = AIMessage(role="user", content=[AITextPart(text=prompt), AIImagePart(url=uri)])

    async def generate_structured_stream(self, context):
        chat = self.chat
        turn = chat.browser.turn
        chat.browser.check_turn(turn)
        if not chat.final.is_set():
            raise asyncio.CancelledError
        if self.image:
            context = context.model_copy(update={"messages": [*context.messages, self.image]})
            # Never reuse a pre-click frame if the post-click capture fails.
            self.image = None
        chat.reply = ""
        start = time.monotonic()
        async with aclosing(super().generate_structured_stream(context)) as stream:
            async for event in stream:
                chat.browser.check_turn(turn)
                if isinstance(event, StreamToolCall):
                    chat.received(None, event.id, event.name, event.arguments)
                elif isinstance(event, StreamTextDelta):
                    chat.hear(None, event.text, "assistant", False)
                elif isinstance(event, StreamDone):
                    elapsed = (time.monotonic() - start) * 1000
                    print(f"Astra · {event.finish_reason} · {elapsed:.0f} ms", flush=True)
                    if event.finish_reason == "stop":
                        chat.hear(None, "", "assistant", True)
                yield event


async def attach_agent(kit, chat, planner):
    # A text channel keeps raw microphone data out of the room and its model history.
    kit.register_channel(WebSocketChannel("commands"))
    kit.register_channel(
        Agent(
            "operator",
            provider=planner,
            system_prompt=SCREEN_PROMPT
            + (
                "\nLa transcription peut déformer un nom. Si la cible est claire,"
                " utilise le libellé exact visible à l’écran."
            ),
            identity_in_prompt=False,
            auto_greet=False,
            tools=[AITool(**tool) for tool in chat.tools],
            tool_handler=chat.handle,
            tool_search=False,
            tool_timeout_seconds=40,
            serialize_room_turns=True,
        )
    )
    await kit.create_room(room_id="live")
    await kit.attach_channel("live", "commands")
    await kit.attach_channel("live", "operator", category=ChannelCategory.INTELLIGENCE)


class LocalTurns:
    def __init__(self, kit, chat, planner, stt, vad):
        self.kit = kit
        self.chat = chat
        self.planner = planner
        self.stt = stt
        self.vad = vad
        self.tasks = set()

    def audio(self, session, frame):
        chat = self.chat
        if chat.stopped.is_set():
            return
        event = self.vad.process(frame, session.id)
        if not event:
            return
        if event.type == VADEventType.SPEECH_START:
            for task in self.tasks:
                task.cancel()
            self.planner.image = None
            print("TEN-VAD · speech start", flush=True)
            chat.speech_start(session)
        elif event.type == VADEventType.SPEECH_END and chat.hearing:
            print("TEN-VAD · speech end", flush=True)
            chat.speech_end(session)
            task = asyncio.create_task(self.respond(chat.browser.turn, event.audio_bytes))
            self.tasks.add(task)
            task.add_done_callback(self.tasks.discard)

    async def respond(self, turn, pcm):
        chat = self.chat
        stage = "Cohere"
        try:
            start = time.monotonic()
            result = await self.stt.transcribe(AudioFrame(pcm, sample_rate=16_000))
            chat.browser.check_turn(turn)
            print(f"Cohere · local · {(time.monotonic() - start) * 1000:.0f} ms", flush=True)
            if not result.text.strip():
                return
            chat.hear(None, result.text, "user", True)
            if chat.stopped.is_set():
                return
            stage = "Astra"
            await chat.screen_task
            chat.browser.check_turn(turn)
            message = InboundMessage(
                channel_id="commands", sender_id="user", content=TextContent(body=chat.transcript)
            )
            response = await self.kit.process_inbound(message, room_id="live")
            if response.error:
                raise response.error
        except Exception as exc:
            if turn == chat.browser.turn and not chat.stopped.is_set():
                # Provider exceptions can include the request body.
                code = getattr(exc, "status_code", None)
                detail = f"HTTP {code}" if isinstance(code, int) else type(exc).__name__
                print(f"{stage} · error · {detail}", flush=True)
                chat.caption(f"{stage} indisponible.")
        finally:
            if turn == chat.browser.turn:
                chat.pending.clear()
                chat.response_end(None)
                self.planner.image = None

    async def close(self):
        self.chat.stop()
        for task in self.tasks:
            task.cancel()
        await asyncio.gather(*self.tasks, return_exceptions=True)
        if self.chat.screen_task:
            await asyncio.gather(self.chat.screen_task, return_exceptions=True)


async def listen(kit, chat, transport, model, effort):
    cursor = chat.browser.cursor
    async with AsyncExitStack() as stack:
        stack.push_async_callback(transport.close)
        try:
            vad = SherpaOnnxVADProvider(
                SherpaOnnxVADConfig.from_local_model("ten-vad", silence_threshold_ms=VAD_SILENCE_MS)
            )
            stack.callback(vad.close)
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
        planner = Astra(chat, model, effort)
        stack.push_async_callback(planner.close)
        await attach_agent(kit, chat, planner)
        turns = LocalTurns(kit, chat, planner, stt, vad)
        stack.push_async_callback(turns.close)
        if chat.stopped.is_set():
            return
        transport.on_audio_received(turns.audio)
        session = await transport.connect("live", "local", "commands")
        await transport.start_listening(session)
        echo = "WebRTC AEC3" if transport.feeds_aec_reference else "AEC off"
        print(
            f"Listening · Mac desktop · FULL SCREEN · {model} ({effort}) · Cohere local · "
            f"TEN-VAD ({VAD_SILENCE_MS} ms silence) · {echo} · silent captions · Ctrl+C to stop",
            flush=True,
        )
        while not chat.stopped.is_set():
            cursor.check()
            chat.desktop.screen.check()
            cursor.state = chat.status(False)
            await asyncio.sleep(0.06)
        cursor.state = "stopped"
