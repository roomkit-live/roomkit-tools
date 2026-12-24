# Installation and compatibility

The Python package and the Rust library crates share one version. Until 1.0,
a minor version may change the API; the changelog says how.

## Availability

| Source | Availability |
| --- | --- |
| Current checkout | Single `roomkit-tools` distribution including the RustO engine |
| GitHub release `v0.2.0` | Base package and optional OCR backend: wheels and source distributions |
| PyPI | Install version 0.8.0 with `python -m pip install roomkit-tools==0.8.0` |
| crates.io | Rust library crates `0.2.0`; the RoomKit Rust adapter through Git only. See [Rust integration](rust.md#add-a-crate) |

Wheels and source distributions are attached to
[GitHub releases](https://github.com/roomkit-live/roomkit-tools/releases). For RoomKit integration, install `roomkit-tools[roomkit]==0.8.0`.

## From source

For the example commands, clone [roomkit-examples](https://github.com/roomkit-live/roomkit-examples)
next to this checkout. Run the following once from the `roomkit-tools` root.

```sh
git clone https://github.com/roomkit-live/roomkit-examples ../roomkit-examples
```

Use CPython 3.12 or newer, a Rust toolchain satisfying the workspace MSRV (1.94),
and a native linker/build environment. The pinned toolchain in
[`rust-toolchain.toml`](../rust-toolchain.toml) is used when building in a checkout.
From its root:

```sh
python3 -m venv .venv
source .venv/bin/activate
python -m pip install .
```

To include the RoomKit Python adapter's dependency:

```sh
python -m pip install '.[roomkit]'
```

An alternative with [uv](https://docs.astral.sh/uv/):

```sh
uv venv --python 3.12
uv pip install '.[roomkit]'
.venv/bin/python ../roomkit-examples/python/tools/files/roomkit_read.py
```

Maturin builds the native extension. The standalone package has no Python
runtime dependencies. The `roomkit` extra requires `roomkit>=0.123`.
Provider-specific extras, such as `roomkit[vllm]`, are installed separately.

## From a GitHub release wheel

A prebuilt wheel does not require Rust. Pip can install it from its release URL:

```sh
python3 -m venv .venv
.venv/bin/python -m pip install \
  "roomkit-tools[roomkit] @ https://github.com/roomkit-live/roomkit-tools/releases/download/v0.8.0/roomkit_tools-0.8.0-cp312-abi3-manylinux_2_34_x86_64.whl"
```

To check its checksum first, download the wheel with the release's `SHA256SUMS`
and install the local file:

```sh
gh release download v0.8.0 --repo roomkit-live/roomkit-tools \
  --pattern 'roomkit_tools-*.whl' --pattern 'SHA256SUMS' --dir dist
(cd dist && sha256sum --check --ignore-missing SHA256SUMS)
.venv/bin/python -m pip install \
  './dist/roomkit_tools-0.8.0-cp312-abi3-manylinux_2_34_x86_64.whl[roomkit]'
```

A source distribution is also attached to the release; installing it compiles
Rust and needs the build environment described above. See the [example index](../examples/README.md) for Python and Rust programs.

## Supported configurations

| Component | Validated configuration |
| --- | --- |
| Python interpreter | Standard CPython 3.12 and 3.14; stable ABI targeting 3.12+ |
| GitHub v0.2.0 wheel | Linux x86_64, glibc 2.34+ |
| Rust minimum | 1.94 |
| RoomKit Python adapter | Dependency range `>=0.123`; automated checks use 0.124.0 |
| Shell and persistent processes | Linux; Windows x86_64 with [Git for Windows](processes.md#windows) |
| 0.8.0 wheels | Linux x86_64, macOS arm64 and Windows x86_64. See [release validation](releasing.md) for the checks on each platform |

The stable ABI allows compatible standard CPython versions; it is not a claim
that every version or platform has been tested. Source builds on other targets
are not a supported-platform promise. On Windows, process tools need Git for
Windows and return an unsupported error without it.

## Verify the installation

```sh
python -c 'from importlib.metadata import version; print(version("roomkit-tools"))'
python -c 'from roomkit_tools import ReadTool; print(ReadTool.definition()["name"])'
```

From a checkout, `python ../roomkit-examples/python/tools/files/discover_files.py` exercises native filesystem
operations. With the RoomKit extra, `python ../roomkit-examples/python/tools/files/roomkit_read.py` also checks
an actual RoomKit tool call using a scripted provider. Neither needs an API key.

[Documentation index](README.md) · [Project overview](../README.md)

## Local OCR

The current checkout includes RustO in `roomkit-tools`. Import it with
`from roomkit_tools import RustoOcr` and supply the model files described in
[OCR configuration](ocr.md). The `roomkit` extra installs the RoomKit adapter dependency.

The GitHub v0.2.0 preview shipped RustO separately. When upgrading an environment
that has the preview plugin, uninstall `roomkit-tools-ocr-rusto` **before** installing
the unified wheel. Both provide the compatibility import `roomkit_tools_ocr_rusto`.
