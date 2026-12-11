#!/usr/bin/env python3
"""Rewrite the public Python API snapshots from freshly built wheels.

Installs roomkit-tools in an isolated environment and records its public
signatures and tool contracts in tests/python.
The Python tests fail while a snapshot differs from the code, and
scripts/api-parity.py compares the Rust crates with these files.
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

MATURIN = ("uv", "tool", "run", "--from", "maturin>=1.15,<2", "maturin")


def run(*arguments: str, cwd: Path) -> None:
    subprocess.run(arguments, cwd=cwd, check=True)


def build(directory: Path, out: Path) -> Path:
    run(
        *MATURIN,
        "build",
        "--locked",
        "--interpreter",
        sys.executable,
        "--out",
        str(out),
        cwd=directory,
    )
    (wheel,) = out.glob("*.whl")
    return wheel


def main() -> None:
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--wheel", type=Path, help="a prebuilt roomkit-tools wheel")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="roomkit-tools-api-") as temporary:
        work = Path(temporary)
        wheel = options.wheel.resolve() if options.wheel else build(root, work / "dist")
        environment = work / "venv"
        run("uv", "venv", "--python", sys.executable, str(environment), cwd=work)
        python = environment / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
        run(
            "uv",
            "pip",
            "install",
            "--python",
            str(python),
            "--no-deps",
            str(wheel),
            cwd=work,
        )
        writer = str(root / "tests/python/api_signatures.py")
        run(
            str(python),
            "-I",
            writer,
            "write",
            "roomkit_tools",
            str(root / "tests/python"),
            "--contracts",
            cwd=work,
        )


if __name__ == "__main__":
    main()
