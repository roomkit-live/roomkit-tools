"""One local French utterance at a time. No recording on startup or disk."""

from __future__ import annotations

import asyncio
import sys

from PySide6.QtCore import QProcess
from roomkit.voice.audio_frame import AudioFrame
from roomkit.voice.capture import LocalMicSource
from roomkit.voice.pipeline.vad.base import VADEventType
from roomkit.voice.pipeline.vad.energy import EnergyVADProvider
from roomkit.voice.stt import SherpaOnnxSTTConfig, SherpaOnnxSTTProvider
from roomkit.voice.utils import pcm16_rms


class Voice:
    def __init__(self):
        self.player = QProcess()
        self.recognizer = None
        self.available = sys.platform == "darwin"

    def silence(self):
        if self.player.state() != QProcess.NotRunning:
            self.player.kill()
            self.player.waitForFinished(500)

    def speak(self, text):
        self.silence()
        if self.available:
            self.player.start("/usr/bin/say", ["-v", "Amélie"])
            # Feed plain speech through stdin. Never interpret the text as flags or commands.
            self.player.write(text.replace("[", "").replace("]", "").encode("utf-8"))
            self.player.closeWriteChannel()

    async def listen(self, source=None, *, level=None):
        if self.recognizer is None:
            config = SherpaOnnxSTTConfig.from_local_model(
                "zipformer-fr-kroko-2025-08-06", tail_padding_s=1.5
            )
            self.recognizer = SherpaOnnxSTTProvider(config)
        audio = await capture(source or LocalMicSource(backlog_seconds=0.1), level)
        result = await self.recognizer.transcribe(AudioFrame(data=audio))
        return result.text.strip()

    async def close(self):
        self.silence()
        if self.recognizer:
            await self.recognizer.close()


async def capture(source, level=None):
    """End on a pause, cancellation or a hard timeout, always releasing the device."""
    queue = asyncio.Queue()
    loop = asyncio.get_running_loop()
    vad = EnergyVADProvider(energy_threshold=230, silence_threshold_ms=1150)
    subscription = source.subscribe(
        lambda frame: loop.call_soon_threadsafe(queue.put_nowait, frame)
    )
    try:
        source.start()
        async with asyncio.timeout(30):
            while True:
                frame = await queue.get()
                if level:
                    level(min(1, pcm16_rms(frame.data) / 2200))
                event = vad.process(frame, "traveller")
                if event and event.type == VADEventType.SPEECH_END and event.audio_bytes:
                    return event.audio_bytes
    finally:
        subscription.unsubscribe()
        source.stop()
