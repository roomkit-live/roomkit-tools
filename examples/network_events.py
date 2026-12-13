"""Print the devices that appear on the local network, leave it and come back."""

from __future__ import annotations

import argparse
import asyncio
import errno
import json

from roomkit_tools import NetworkEventSource, ToolError


async def observe(known: list[str], grace_period_ms: int | None) -> None:
    source = await NetworkEventSource.create(known=known, grace_period_ms=grace_period_ms)
    print("Baseline taken; listening.", flush=True)
    try:
        async for event in source:
            print(json.dumps(event), flush=True)
    finally:
        source.close()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--known",
        metavar="ID",
        action="append",
        default=[],
        help="a device identifier seen before, such as cast:0123 or host:printer.local",
    )
    parser.add_argument(
        "--grace-period-ms",
        type=int,
        help="how long a device may stay silent before a sweep checks it (default 300000)",
    )
    args = parser.parse_args()
    try:
        asyncio.run(observe(args.known, args.grace_period_ms))
    except KeyboardInterrupt:
        pass
    except ToolError as error:
        code = getattr(error, "errno", None)
        detail = f" ({errno.errorcode.get(code, 'unknown')}, errno={code})" if code else ""
        parser.exit(1, f"{error}{detail}\n")


if __name__ == "__main__":
    main()
