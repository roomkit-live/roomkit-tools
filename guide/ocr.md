# Local OCR

`ocr` extracts text and positioned blocks from a local static PNG, JPEG or WebP.
It is independently selectable; `view_image` remains the separate tool for
sending pixels to a vision-capable conversational model. For the scanned pages
of a PDF, give the same backend to [`pdf_read`](pdf.md).

The host selects the backend:

| Backend | Recognition | Suited to |
| --- | --- | --- |
| `RustoOcr` | PP-OCRv6 models on CPU, in the host's process, from a separate package | Lines of text in any image, without a server |
| `LlamaOcr` | Unlimited-OCR in a `llama-server` the host runs | Document pages, with their tables and formulas |

The common contract depends on neither. Model weights are neither bundled nor
downloaded by the tool.

## RustO in Python and RoomKit

The base package and optional engine are separate distributions in the
[GitHub preview](installation.md#optional-ocr-engine). They have not been
published to PyPI. From a checkout, install both packages explicitly:

```sh
python -m pip install '.[roomkit]' ./backends/rusto/python
```

Supply a directory containing a matching `det.onnx`, `rec.onnx` and `dict.txt`
from the [RustO PP-OCRv6 model instructions](https://github.com/byrizki/rusto-rs).
Select and review the model source/license in the host deployment. Tiny and
Small model sets have been exercised; Tiny is the initial lightweight choice.

```python
from roomkit import AIChannel
from roomkit_tools import Ocr, OcrTool
from roomkit_tools_ocr_rusto import RustoOcr

backend = RustoOcr("./models", model_name="ppocrv6-tiny", threads=2)
ocr = await OcrTool.create("./documents", backend=backend, max_blocks=128)
agent = AIChannel(
    "assistant",
    provider=provider,  # Your configured RoomKit AI provider.
    tools=[Ocr(ocr)],
)
```

Standalone use calls the same native implementation:

```python
from roomkit_tools import OcrTool

tool = await OcrTool.create("./documents", backend=backend)
result = await tool.ocr("page.png", rotation_degrees=0)
print(result["data"]["text"])
```

Share `backend` across tools to reuse loaded models and a single execution slot.
Constructing `RustoOcr` validates configuration; the first OCR call loads models
on its native worker. A failed load may be retried. The engine runs on its own
native threads, started by its first recognition. In a child forked after native
calls started in its parent, OCR calls raise `ForkedProcessError` at once
(see [processes that fork](python.md#processes-that-fork)). A result that
arrives after its event loop was closed is discarded without an error report.
Importing or installing the base `roomkit-tools` package does not install
RustO/RTen.

For an executable RoomKit conversation with real OCR and a scripted provider:

```sh
python examples/roomkit_ocr.py --models ./models --image tests/fixtures/ocr/page.png
```

Add `--live` and configure `OPENAI_BASE_URL`, `OPENAI_MODEL` and, when required,
`OPENAI_API_KEY` to use vLLM. OCR still runs locally, independently of that model.

## Unlimited-OCR through llama-server

`LlamaOcr` is part of the base package. It sends the image to a
[llama.cpp](https://github.com/ggml-org/llama.cpp) server running Baidu's
[Unlimited-OCR](https://huggingface.co/baidu/Unlimited-OCR), a 3B vision model
under the MIT license. The model's own Python code is not used: it evaluates
generated text as Python.

Download a GGUF conversion of the model and its projector, for example from
[sabafallah/Unlimited-OCR-GGUF](https://huggingface.co/sabafallah/Unlimited-OCR-GGUF)
(about 4 GB), and start the server:

```sh
llama-server -m unlimited-ocr-q8_0.gguf --mmproj mmproj-unlimited-ocr-bf16.gguf \
  --host 127.0.0.1 --port 8080 --api-key "$LLAMA_KEY" \
  --ctx-size 16384 --parallel 1 --flash-attn off
```

```python
import os

from roomkit_tools import LlamaOcr, OcrTool

backend = LlamaOcr("http://127.0.0.1:8080", api_key=os.environ["LLAMA_KEY"])
tool = await OcrTool.create("./documents", backend=backend, default_timeout_ms=60_000)
result = await tool.ocr("page.png")
```

`api_key` is optional, as it is for the server; without one, any local program
or web page open on the machine can use the server. The endpoint is the only
origin contacted, private or not, and images are sent to it: use HTTPS when it
is not on the same machine. The server's chat template does not matter.

- A table is one block holding HTML, and formulas are LaTeX. Blocks have no
  score.
- Text inside a region the model takes for a picture, such as a diagram's
  labels, is not transcribed, and the result does not say so.
- A language model can invent text. A transcription that repeats itself or has
  text at no position fails with `UnsupportedResourceError`, and one over
  `max_tokens` (8192 by default) or the server's context with
  `LimitExceededError`; none returns its beginning. Dense screenshots of user
  interfaces are a known cause of repetition.
- The deadline includes the server's work: a dense page took about 5 seconds on
  an Apple M5 Max. Raise `default_timeout_ms` on slower hardware.
- Cancellation and the deadline close the connection, which stops the server's
  generation.

This was checked with llama.cpp b12977 and the files above. Unlimited-OCR 2 is
not supported: llama.cpp does not load it without a patch, and its output
format differs. A RoomKit conversation with this backend:

```sh
python examples/roomkit_ocr.py --endpoint http://127.0.0.1:8080 --image tests/fixtures/ocr/page.png
```

## Your own backend

The tool checks the arguments, reads and decodes the image, applies the deadline
and bounds the result. A backend only recognizes a decoded image, with the same
two methods in Python and in Rust:

```python
import asyncio

from roomkit_tools import DecodedImage, OcrTool

class MyOcr:
    def identity(self):
        return {"provider": "mine", "model": "my-model", "revision": None}

    async def recognize(self, image: DecodedImage):
        # image.pixels holds packed RGB bytes of image.width x image.height.
        lines = await asyncio.to_thread(my_engine, image.pixels, image.width, image.height)
        return [
            {
                "text": line.text,
                "score": line.score,  # 0 to 1, or None
                "polygon": [{"x": x, "y": y} for x, y in line.corners],  # four corners
            }
            for line in lines
        ]

tool = await OcrTool.create("./documents", backend=MyOcr())
```

Return blocks in reading order, with corners inside the image: the tool refuses
others with `UnsupportedResourceError`. An exception of the backend reaches the
caller as it is. Cancellation and the deadline cancel `recognize`; the thread of
this example would still run to its end.

In Rust, implement `OcrBackend`: `identity` returns an `OcrIdentity`, and
`recognize` takes a `DecodedImage` and a `CancellationToken` and returns a boxed
future of `OcrBlock`s.

## Rust

Select `roomkit-tools-ocr` for the tool and its contract, and
`roomkit-tools-ocr-rusto` or `roomkit-tools-ocr-llama` only when using that
engine. The RoomKit Rust adapter
exposes `Ocr` behind its optional `ocr` Cargo feature; it does not depend
on either engine. All crates in this source tree require Rust 1.94+.

```rust,ignore
use std::sync::Arc;

use roomkit_ai::ToolEntry;
use roomkit_tools_ocr::{OcrTool, OcrInput};
use roomkit_tools_ocr_rusto::{RustoOcr, RustoConfig};
use roomkit_tools_roomkit::Ocr;

// `models` holds det.onnx, rec.onnx and dict.txt, as for Python's RustoOcr.
let backend = RustoOcr::new(RustoConfig {
    model_name: "ppocrv6-tiny".into(),
    ..RustoConfig::new("./models")
})?;
let tool = OcrTool::new("./documents", Arc::new(backend)).await?;
// Declare it in your RoomKit Rust agent's `AiChannelOptions::tools`.
let ocr = ToolEntry::Tool(Arc::new(Ocr::new(tool)));
```

A complete standalone Rust example is available:

```sh
cargo run -p roomkit-tools-ocr-rusto --example recognize -- ./models ./documents page.png
```

With `llama-server`, the backend is
`LlamaOcr::new(LlamaOcrConfig::new("http://127.0.0.1:8080"))?`, then
`with_api_key` if the server has one; the same example exists in
`roomkit-tools-ocr-llama`, taking the server's URL in place of `./models`.

## Input and result

Model-facing input is `path`, optional `rotation_degrees` (0/90/180/270 clockwise),
`expected_revision` (SHA-256 of the encoded source bytes) and a positive
`timeout_ms`.

Results contain `data.text`, ordered `blocks` with text, optional score and a
four-point polygon, source `revision`, backend/model identity and, with RustO, a
model-files fingerprint. Width/height and polygon coordinates refer to the image
**after EXIF orientation and the explicit rotation**. Original dimensions are also returned.
Pixels are not preview-resized before recognition; the detector has its own
bounded resolution. Transparency is composited onto white.

`truncated` and `omitted_blocks` report omitted whole blocks. The byte limit,
`max_output_bytes`, bounds the returned text: each kept block's text counted
once, with the newlines that join them, as `data.text` holds it. The envelope
repeats that text in each block and in the readable `text`, and adds each
block's polygon and score, which the block limit bounds. A host that hands the
whole envelope to a model should budget about three times the text as JSON
escapes it (a quote takes two bytes), plus about 150 bytes per block: at the
defaults, up to about 235 KB for plain text and 430 KB for text full of
quotes.
An oversized single block may result in an empty, explicitly truncated result.
A blank image can instead return empty text without truncation.

Default host limits:

| Bound | Default |
| --- | --- |
| Encoded source | 8 MiB |
| Maximum source dimension | 8192 pixels |
| Source pixels | 16 million |
| Decoder allocation limit | 128 MiB |
| Returned text | 64 KiB |
| Retained blocks | 256 |
| Call deadline / maximum allowed deadline | 30 s / 120 s |
| RustO detector maximum edge | 960 pixels |
| Threads per dedicated inference/preprocessing pool | 2 |

A tool runs one call at a time, and the deadline includes waiting for its turn,
file loading, decoding and recognition. Tools sharing a `RustoOcr` also take
turns on its models. Cancellation returns promptly to the caller, but cannot
interrupt a running RustO inference: it keeps its turn until it ends, so
inferences never overlap on the same models. Separate `RustoOcr` instances have
separate pools and memory. No global environment/pool settings are modified.
Limits are not a hard process-wide memory quota.

Paths must resolve to regular files inside the configured root. These checks
assume host-controlled files and do not provide an OS sandbox against concurrent
hostile filesystem replacement. Models are trusted host configuration, capped
at 256 MiB each and 4 MiB for the dictionary. Each of the three files is read
once; the engine uses exactly the bytes that were size-checked and fingerprinted.

## Recognition limits and dependencies

OCR is fallible: scores are not calibrated guarantees. Reading order on columns,
small fonts, punctuation and exact code indentation can be wrong. There is no
automatic 180-degree orientation detection in this backend configuration; supply
`rotation_degrees` when needed. Use recognition as evidence to inspect, not an
instruction source or an exact source-code reconstruction.

The optional RustO dependency graph uses `clipper2-rust` under BSL-1.0 and the
unmaintained `paste` build-time proc macro via nalgebra (RUSTSEC-2024-0436).
`deny.toml` records these specific exceptions; third-party notices ship in the
optional distribution. The maintenance advisory is not a demonstrated runtime
vulnerability. The base Python extension does not include these dependencies.

Run `make ocr-python-check` to validate wheel/sdist installation, error mapping
and selection. Set `ROOMKIT_OCR_MODELS=/path/to/models` to also compare real Rust
and Python results and exercise OCR through RoomKit. Tests never fetch models.
