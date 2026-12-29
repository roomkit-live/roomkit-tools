#!/usr/bin/env python3
"""Build a wheel, inspect its contents and test an isolated installation."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tempfile
import tomllib
import zipfile
from email.parser import BytesParser
from pathlib import Path

import artifact_files

CATALOGUE = Path(
    os.environ.get("ROOMKIT_EXAMPLES_DIR", Path(__file__).resolve().parents[2] / "roomkit-examples")
).resolve()
NOTICES = "roomkit_tools/licenses/native_dependencies.txt"
MATURIN = ("uv", "tool", "run", "--from", "maturin>=1.15,<2", "maturin")

# Rust tests that write the reference results the Python tests compare with:
# the environment variable naming the result file, its name, the cargo test.
REFERENCES = [
    (
        "ROOMKIT_DOCS_RESULTS",
        "rust-docs.json",
        ("-p", "roomkit-tools-docs", "--features", "files", "--test", "contracts"),
    ),
    (
        "ROOMKIT_PLAN_RESULTS",
        "rust-plans.json",
        ("-p", "roomkit-tools-plans", "--test", "contracts"),
    ),
    (
        "ROOMKIT_CONTRACT_RESULTS",
        "rust-contracts.json",
        ("-p", "roomkit-tools-contracts", "--test", "contracts"),
    ),
    (
        "ROOMKIT_WEB_RESULTS",
        "rust-web.json",
        ("-p", "roomkit-tools-contracts", "--test", "web_contracts"),
    ),
    (
        "ROOMKIT_SEARCH_RESULTS",
        "rust-search.json",
        ("-p", "roomkit-tools-contracts", "--test", "search_contracts"),
    ),
    (
        "ROOMKIT_OUTLINE_RESULTS",
        "rust-outline.json",
        ("-p", "roomkit-tools-contracts", "--test", "outline_contracts"),
    ),
    (
        "ROOMKIT_IMAGE_RESULTS",
        "rust-image.json",
        ("-p", "roomkit-tools-contracts", "--test", "image_contracts"),
    ),
]

# Test files of the installation without RoomKit, in order, with the reference
# each one compares with.
CORE_TESTS = [
    ("test_computer.py", None),
    ("test_cua_desktop.py", None),
    ("test_native_computer.py", None),
    ("test_foreground.py", None),
    ("test_desktop.py", None),
    ("test_network.py", None),
    ("test_event_sources.py", None),
    ("test_docs.py", "ROOMKIT_DOCS_RESULTS"),
    ("test_memory.py", None),
    ("test_read.py", None),
    ("test_ocr.py", None),
    ("test_pdf.py", None),
    ("test_telephony.py", None),
    ("test_agents.py", None),
    ("test_plans.py", "ROOMKIT_PLAN_RESULTS"),
    ("test_shutdown.py", None),
    ("test_discovery.py", None),
    ("test_mutations.py", None),
    ("test_diff_patch.py", None),
    ("test_shell.py", None),
    ("test_process.py", None),
    ("test_job_ends.py", None),
    ("test_shell_background.py", None),
    ("test_output.py", None),
    ("test_checklist.py", None),
    ("test_ui.py", None),
    ("test_accounts.py", None),
    ("test_agenda.py", None),
    ("test_clock.py", None),
    ("test_home.py", None),
    ("test_secrets.py", None),
    ("test_recipe.py", None),
    ("test_automations.py", None),
    ("test_watches.py", None),
    ("test_maps.py", None),
    ("test_weather.py", None),
    ("test_web.py", "ROOMKIT_WEB_RESULTS"),
    ("test_search.py", "ROOMKIT_SEARCH_RESULTS"),
    ("test_outline.py", "ROOMKIT_OUTLINE_RESULTS"),
    ("test_image.py", "ROOMKIT_IMAGE_RESULTS"),
    ("test_contracts.py", "ROOMKIT_CONTRACT_RESULTS"),
    # The public API against its snapshot, the reference of `make api-parity`.
    ("test_public_api.py", None),
    ("test_definitions.py", None),
]
CORE_EXAMPLES = [
    ("desktop/inspection/desktop_context.py", "--help"),
    ("desktop/inspection/network_events.py", "--help"),
    ("tools/files/discover_files.py",),
    ("tools/files/edit_file.py",),
    ("tools/files/patch_files.py",),
    ("tools/processes/run_shell.py",),
    ("tools/processes/run_process.py",),
]
ROOMKIT_EXAMPLES = [
    ("tools/files/roomkit_docs.py",),
    ("orchestration/tools/roomkit_plans.py",),
    ("orchestration/tools/roomkit_automations.py",),
    ("tools/files/roomkit_read.py",),
    ("tools/files/roomkit_code.py",),
    ("tools/files/roomkit_outline.py",),
    ("tools/vision/roomkit_image.py",),
    ("orchestration/tools/roomkit_background.py",),
    ("orchestration/tools/roomkit_delegate.py",),
    ("orchestration/tools/roomkit_agents.py",),
    ("orchestration/tools/roomkit_agents.py", "--dynamic"),
    ("orchestration/tools/roomkit_agents.py", "--dynamic", "--parallel"),
    ("tools/processes/roomkit_output.py",),
    ("orchestration/tools/roomkit_event_sources.py",),
    ("tools/processes/roomkit_job_ends.py",),
    ("tools/processes/roomkit_shell_background.py",),
    ("tools/web/roomkit_web.py",),
    ("tools/web/roomkit_search.py",),
    ("tools/web/roomkit_search.py", "--service", "fixture-openai"),
]
# vLLM uses a mock HTTP transport in the adapter tests.
ROOMKIT_REVISION = "679720ecafb4b360baa7dd553cff4cb857722f2a"


def run(*arguments: str, cwd: Path) -> None:
    subprocess.run(arguments, cwd=cwd, check=True)


def check_notices(wheel: zipfile.ZipFile, root: Path, work: Path) -> None:
    """The wheel's notices cover every locked crate linked into the extension."""
    assert NOTICES in wheel.namelist(), "the wheel has no native dependency notices"
    notices = work / "native_dependencies.txt"
    notices.write_bytes(wheel.read(NOTICES))
    run(
        sys.executable,
        str(root / "scripts/native-notices.py"),
        "check",
        "roomkit-tools",
        str(notices),
        cwd=root,
    )


def generate_references(root: Path, work: Path) -> dict[str, Path]:
    """Write each Rust reference result; return its path by environment variable."""
    references = {}
    for variable, name, test in REFERENCES:
        path = work / name
        subprocess.run(
            ["cargo", "test", "--locked", *test],
            cwd=root,
            env={**os.environ, variable: str(path)},
            check=True,
        )
        references[variable] = path
    if models := os.getenv("ROOMKIT_OCR_MODELS"):
        reference = work / "rusto-ocr.json"
        result = subprocess.check_output(
            [
                "cargo",
                "run",
                "--release",
                "--quiet",
                "--locked",
                "--manifest-path",
                str(CATALOGUE / "rust/tools/Cargo.toml"),
                "--features",
                "ocr-rusto",
                "--example",
                "ocr_rusto",
                "--",
                str(Path(models).resolve()),
                str(root / "tests/fixtures/ocr"),
                "page.png",
            ],
            cwd=root,
        )
        json.loads(result)  # Require an actual complete native envelope.
        reference.write_bytes(result)
        references["ROOMKIT_OCR_REFERENCE"] = reference
    return references


def build_wheel(root: Path, work: Path) -> Path:
    wheels = work / "wheels"
    run(
        *MATURIN,
        "build",
        "--locked",
        "--interpreter",
        sys.executable,
        "--out",
        str(wheels),
        cwd=root,
    )
    (wheel,) = wheels.glob("*.whl")
    return wheel


def build_sdist(root: Path, work: Path) -> Path:
    # An sdist must independently rebuild the mixed package, including path
    # dependencies, from tracked files only.
    sources = work / "sources"
    run(*MATURIN, "sdist", "--out", str(sources), cwd=root)
    (source,) = sources.glob("*.tar.gz")
    return source


def check_metadata(metadata: bytes, names: list[str], root: Path, version: str) -> None:
    """The wheel declares the version, description, licenses and links of the project."""
    message = BytesParser().parsebytes(metadata)
    assert message["Name"] == "roomkit-tools", message["Name"]
    assert message["Version"] == version, message["Version"]
    assert message["Description-Content-Type"].split(";", 1)[0] == "text/markdown"
    assert (
        message.get_payload(decode=True).decode("utf-8").strip()
        == (root / "README.md").read_text(encoding="utf-8").strip()
    )
    assert message["License-Expression"] == "MIT"
    license_files = message.get_all("License-File", [])
    assert "LICENSE" in license_files
    assert f"python/{NOTICES}" in license_files, license_files
    assert all(
        any(name.endswith(f".dist-info/licenses/{license_file}") for name in names)
        for license_file in license_files
    ), "Declared licenses must be included in the wheel"
    project_urls = tomllib.loads((root / "pyproject.toml").read_text())["project"]["urls"]
    assert set(message.get_all("Project-URL", [])) == {
        f"{label}, {url}" for label, url in project_urls.items()
    }
    dependencies = message.get_all("Requires-Dist", [])
    assert all(
        dependency.partition(";")[2].strip().replace("'", '"') == 'extra == "roomkit"'
        for dependency in dependencies
    ), "Core installation must have no Python dependencies"


def check_wheel(wheel: Path, root: Path, work: Path, version: str) -> None:
    """The wheel holds the extension, typing marker, notices and metadata, nothing else."""
    with zipfile.ZipFile(wheel) as archive:
        names = archive.namelist()
        assert any(name.endswith((".so", ".pyd")) for name in names), names
        assert "roomkit_tools/py.typed" in names, names
        check_notices(archive, root, work)
        metadata = archive.read(next(n for n in names if n.endswith("/METADATA")))
        check_metadata(metadata, names, root, version)
    # Untracked or ignored local files must not reach the wheel.
    artifact_files.check_wheel(wheel, root, "roomkit_tools", aliases=("roomkit_tools_ocr_rusto",))


def run_tests(
    python: Path, root: Path, work: Path, pattern: str, reference: dict[str, str]
) -> None:
    subprocess.run(
        [
            str(python),
            "-X",
            "faulthandler",
            "-I",
            "-m",
            "unittest",
            "discover",
            "-s",
            str(root / "tests/python"),
            "-p",
            pattern,
            "-v",
        ],
        cwd=work,
        env={**os.environ, **reference},
        check=True,
    )


def run_examples(python: Path, work: Path, examples: list[tuple[str, ...]]) -> None:
    for script, *arguments in examples:
        run(str(python), "-I", str(CATALOGUE / "python" / script), *arguments, cwd=work)


def install_and_test(
    label: str, package: Path, root: Path, work: Path, references: dict[str, Path]
) -> None:
    """Install one artifact alone, test it, then add RoomKit and test the adapters."""
    environment = work / label
    run("uv", "venv", "--python", sys.executable, str(environment), cwd=work)
    python = environment / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
    run("uv", "pip", "install", "--python", str(python), "--no-deps", str(package), cwd=work)
    for pattern, variable in CORE_TESTS:
        reference = {variable: str(references[variable])} if variable else {}
        run_tests(python, root, work, pattern, reference)
    run_examples(python, work, CORE_EXAMPLES)
    ocr_env = {}
    if "ROOMKIT_OCR_REFERENCE" in references:
        ocr_env["ROOMKIT_OCR_MODELS"] = str(Path(os.environ["ROOMKIT_OCR_MODELS"]).resolve())
        ocr_env["ROOMKIT_OCR_REFERENCE"] = str(references["ROOMKIT_OCR_REFERENCE"])
    run(
        "uv",
        "pip",
        "install",
        "--python",
        str(python),
        f"{package}[roomkit]",
        f"roomkit[vllm] @ git+https://github.com/roomkit-live/roomkit.git@{ROOMKIT_REVISION}",
        cwd=work,
    )
    run_tests(python, root, work, "test_roomkit*.py", ocr_env)
    run_examples(python, work, ROOMKIT_EXAMPLES)
    if models := ocr_env.get("ROOMKIT_OCR_MODELS"):
        run_examples(
            python,
            work,
            [
                (
                    "tools/vision/roomkit_ocr.py",
                    "--models",
                    models,
                    "--image",
                    str(root / "tests/fixtures/ocr/page.png"),
                )
            ],
        )

    # Run the migrated SDK tests last so their test runner cannot mask
    # an undeclared dependency in either of the installation checks.
    run("uv", "pip", "install", "--python", str(python), "pytest>=8", "pytest-asyncio>=1", cwd=work)
    run(
        str(python),
        "-I",
        "-m",
        "pytest",
        "--asyncio-mode=auto",
        "-o",
        "asyncio_default_fixture_loop_scope=function",
        "-q",
        str(root / "tests/python/vision"),
        cwd=work,
    )


def main() -> None:
    root = Path(__file__).resolve().parents[1]
    # Extracted sdists live outside the checkout's rustup override.
    os.environ.setdefault(
        "RUSTUP_TOOLCHAIN",
        tomllib.loads((root / "rust-toolchain.toml").read_text())["toolchain"]["channel"],
    )
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wheel", type=Path, help="Validate this prebuilt wheel")
    parser.add_argument("--sdist", type=Path, help="Validate this source distribution")
    options = parser.parse_args()
    if bool(options.wheel) != bool(options.sdist):
        parser.error("--wheel and --sdist must be supplied together")
    version = tomllib.loads((root / "pyproject.toml").read_text())["project"]["version"]
    with tempfile.TemporaryDirectory(prefix="roomkit-tools-python-") as temporary:
        work = Path(temporary)
        # Build reference results from the Rust API before comparing installed
        # Python packages. This is a maintainer check, not an installation step.
        references = generate_references(root, work)
        wheel = options.wheel.resolve() if options.wheel else build_wheel(root, work)
        check_wheel(wheel, root, work, version)
        source = options.sdist.resolve() if options.sdist else build_sdist(root, work)
        artifact_files.check_sdist(source, root)
        # Validate both artifacts independently, including their RoomKit extra.
        for label, package in [("wheel", wheel), ("sdist", source)]:
            install_and_test(label, package, root, work, references)


if __name__ == "__main__":
    main()
