"""Print local macOS context changes for explicitly selected applications."""

from __future__ import annotations

import argparse
import asyncio
import json

from roomkit_tools import DesktopContextSource, ToolError


async def observe(source: DesktopContextSource) -> None:
    try:
        async for event in source:
            print(json.dumps(event), flush=True)
    finally:
        source.close()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("applications", metavar="BUNDLE_ID", nargs="+", help="approved application")
    parser.add_argument("--domain", action="append", default=[], help="share this exact hostname")
    parser.add_argument(
        "--keyboard-activity", action="store_true", help="include terminal activity"
    )
    parser.add_argument(
        "--browser-keyboard-activity",
        action="store_true",
        help="include keyboard activity while a selected browser domain is visible",
    )
    args = parser.parse_args()
    try:
        factory = (
            DesktopContextSource.with_browser_keyboard_activity
            if args.browser_keyboard_activity
            else DesktopContextSource
        )
        source = factory(
            args.applications, domains=args.domain, keyboard_activity=args.keyboard_activity
        )
        asyncio.run(observe(source))
    except KeyboardInterrupt:
        pass
    except ToolError as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
