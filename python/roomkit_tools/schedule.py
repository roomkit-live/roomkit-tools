"""Time as a source of observations, independent of delivery and actions."""

from . import _native
from ._events import _EventStream


class Schedule:
    """Choose one absolute timestamp, an elapsed interval or a five-field cron.

    Use ISO timestamps with an explicit UTC offset. Intervals first fire one
    period after the anchor (default now). Cron uses numeric fields in the
    given IANA time zone (default UTC). Missing local times are skipped and
    repeated times fire once, at the earlier instant.
    """

    def __init__(
        self,
        *,
        once: str | None = None,
        interval_seconds: int | None = None,
        cron: str | None = None,
        timezone: str | None = None,
        anchor: str | None = None,
    ) -> None:
        if interval_seconds is not None and (
            type(interval_seconds) is not int or not 0 < interval_seconds < 2**64
        ):
            raise _native.InvalidInputError("Expected a positive integer number of seconds.")
        self._native = _native._Schedule(once, interval_seconds, cron, timezone, anchor)

    def next_after(self, after: str) -> str | None:
        """Preview the first UTC occurrence strictly after this instant, if any."""
        return self._native.next_after(after)


class ScheduleEventSource(_EventStream):
    """Yield future occurrences as schedule_due events with a UTC scheduled_at.

    The stream ends after a one-time event. Reopening skips past occurrences.
    An already armed occurrence can arrive late, without a burst of missed ticks.
    """

    def __init__(self, schedule: Schedule) -> None:
        self._native = _native._EventStream.schedule(schedule._native)
