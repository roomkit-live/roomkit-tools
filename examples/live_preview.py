"""Start one provisional Responses stream. Only the agent may consume its events."""

import asyncio
import time
from collections.abc import AsyncGenerator
from contextlib import aclosing
from dataclasses import dataclass

from roomkit.providers.ai import AIContext, AIImagePart, AIMessage, AITextPart


@dataclass(repr=False)
class Preview:
    turn: int
    started: float
    number: int
    context: AIContext
    stream: AsyncGenerator
    first: asyncio.Task

    async def close(self):
        self.first.cancel()
        await asyncio.gather(self.first, return_exceptions=True)
        await self.stream.aclose()


class EarlyPlanning:
    """A single-use prediction for a stateless Responses request in this demo."""

    def __init__(self):
        self.prompt = None
        self.tools = []
        self.history = []
        self.pending = None

    def remember(self, context, answer):
        # Carry only the last completed conversation. RoomKit drops the transient
        # observation and provider replay metadata when it builds a new turn.
        self.history = None
        if not context.messages or not answer.strip():
            return
        observation = context.messages[-1]
        if (
            observation.role != "user"
            or not isinstance(observation.content, list)
            or not any(isinstance(item, AIImagePart) for item in observation.content)
        ):
            return
        messages = context.messages[:-1]
        if any(
            isinstance(item, AIImagePart)
            for message in messages
            if isinstance(message.content, list)
            for item in message.content
        ):
            return
        self.prompt = context.system_prompt
        self.tools = context.tools
        self.history = [m.model_copy(update={"metadata": {}}) for m in messages]
        self.history.append(AIMessage(role="assistant", content=answer.strip()))

    def begin(self, turn, number, text, view, generate):
        if (
            self.history is None
            or not self.tools
            or not view
            or not view.image
            or self.pending is not None
        ):
            return False
        context = AIContext(
            messages=[
                *self.history,
                AIMessage(role="user", content=text),
                AIMessage(role="user", content=[AITextPart(text=view.description), view.image]),
            ],
            system_prompt=self.prompt,
            tools=self.tools,
        )
        stream = generate(context)
        # Advance the provider only. No provisional messages in the room, no
        # captions, tool handlers, cursor events or changes to the speech gate.
        self.pending = Preview(
            turn, time.monotonic(), number, context, stream, asyncio.create_task(anext(stream))
        )
        print(f"Astra · preview · request {number}", flush=True)
        return True

    async def discard(self, turn=None):
        if self.pending and (turn is None or self.pending.turn == turn):
            pending, self.pending = self.pending, None
            await pending.close()
            print(f"Astra · preview discarded · request {pending.number}", flush=True)

    async def events(self, planner, context, generate):
        pending, self.pending = self.pending, None
        if pending:
            try:
                # Compare the entire wire request, including tool declarations,
                # history, current text, visual ids and the actual screen image.
                if pending.turn == planner.chat.browser.turn and planner.same_request(
                    pending.context, context
                ):
                    lead = (time.monotonic() - pending.started) * 1000
                    try:
                        first = await pending.first
                    except Exception:
                        pass  # No events delivered. Fall through to the ordinary request.
                    else:
                        print(
                            f"Astra · preview reused · {lead:.0f} ms head start "
                            f"· request {pending.number}",
                            flush=True,
                        )
                        yield first
                        async for event in pending.stream:
                            yield event
                        return
            finally:
                await pending.close()
            print(f"Astra · preview discarded · request {pending.number}", flush=True)
        planner.generations += 1
        async with aclosing(generate(context)) as stream:
            async for event in stream:
                yield event
