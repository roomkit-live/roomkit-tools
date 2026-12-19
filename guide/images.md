# Local image viewing

`view_image` is independent of `read`, which keeps its text-only contract,
and does not require Python imaging
libraries or a model provider for standalone preparation.

Select it directly in a RoomKit Python agent with a vision-capable provider:

```python
from roomkit import AIChannel
from roomkit_tools import ViewImage, ViewImageTool

agent = AIChannel(
    "assistant",
    provider=vision_provider,  # A configured RoomKit provider/model accepting images.
    tools=[ViewImage(await ViewImageTool.create("./workspace", max_edge=2048))],
)
```

The model calls `view_image` with `{"path": "screenshot.png"}` and an optional
positive `timeout_ms`. The adapter returns `AITextPart` metadata and an `AIImagePart`
containing actual pixels. RoomKit performs provider-specific multimodal encoding;
base64 is not included in ordinary tool text. This tool supplies pixels, not OCR
or a generated caption. The host must select a model that accepts images: one that
does not reads the metadata followed by `[image]`.

Without RoomKit, inside an async function:

```python
from roomkit_tools import ViewImageTool

tool = await ViewImageTool.create("./workspace", max_edge=2048)
result = await tool.view("screenshot.png")
metadata = result["data"]
pixels = metadata["image"]  # mime_type and complete base64; deliver as image content.
```

Rust hosts use `ViewImageTool::new(root).await?`, optionally `with_limits(...)`,
then `view(ViewImageInput::new(path), &cancel).await?`.
`result.data.image` holds the same `mime_type` (`image/png` once serialized) and
`base64`: as in Python, deliver them as image content, for instance as the data URL
`data:<mime_type>;base64,<base64>`.

The RoomKit **Rust** adapter exposes `ViewImage` behind its optional `image` Cargo
feature. It answers as Python's does: `ToolResult::Parts`, the same metadata text
and an image part with the data URL.

```rust,ignore
use std::sync::Arc;

use roomkit_ai::ToolEntry;
use roomkit_tools_image::ViewImageTool;
use roomkit_tools_roomkit::ViewImage;

let tool = ViewImageTool::new("./workspace").await?;
// Declare it in your RoomKit Rust agent's `AiChannelOptions::tools`.
let view_image = ToolEntry::Tool(Arc::new(ViewImage::new(tool)));
```

Static PNG, JPEG and WebP are detected from bytes, independently of extensions.
The tool applies EXIF orientation, reduces oversized images while preserving
aspect ratio, and re-encodes to 8-bit PNG, preserving alpha and stripping source
metadata. It does not upscale or perform color-profile conversion. Animated
PNG/WebP, GIF, SVG, PDF (see [`pdf_read`](pdf.md)) and remote URLs are unsupported. The source is unchanged.
Results include its workspace-relative `path` (the host's absolute path is not
returned), its SHA-256 `revision`, original and preview dimensions,
`orientation_applied`, `resized`, and byte counts. Photographs compress poorly
as PNG: a preview over the output budget is made again from the source with an
edge three quarters as long, until its PNG fits, and `resized` is set. The
size depends on the picture: at the defaults, a detailed 3840×2160 photograph
gets, for example, a 1536×864 preview, and a smooth one 2048×1152. An image
whose preview fits at no size fails explicitly; it is never returned as a
partial image.

Host defaults are 10 MiB input, 16,384 pixels per source edge, 16,777,216 source
pixels, 128 MiB of best-effort decoder allocations, a 2,048-pixel preview edge,
and 4 MiB of encoded PNG output (before base64 expansion). The default deadline
is 10 seconds, including queueing and I/O, with a 120-second per-call maximum.
These are configurable host limits. The decoder allocation setting is not a
total process memory quota. Two worker slots are shared by clones of each tool;
cancellation/deadlines return promptly, but decode/resize cannot be interrupted
mid-stage and retain their slot until they stop.

Peak memory per slot exceeds `max_decode_bytes`: the decoded image, an
orientation copy and the resize filter's 32-bit float intermediate can be alive
together. Measured peak growth for 4096×4096 sources at the defaults (VmHWM,
Linux x86-64 release build):

| Source | Decoded | Peak |
| --- | --- | --- |
| 8-bit RGB PNG, or JPEG with EXIF rotation | 48 MiB | 189 MiB |
| 8-bit RGBA PNG | 64 MiB | 208 MiB |
| 16-bit RGBA PNG (the `max_decode_bytes` limit) | 128 MiB | 289 MiB |

Budget about 2.25 × `max_decode_bytes` per slot, so roughly 580 MiB with both
slots busy at the defaults. A path that lexically leaves
the root is refused before any filesystem lookup; symlinks are checked after
canonicalization, and a path beneath a symlink that leads outside the root is
refused whether or not it exists there (see [filesystem tools](filesystem.md)
for a dangling link's own target). Root containment assumes a host-controlled
workspace, not hostile concurrent path replacement or an OS sandbox.

`cargo run --manifest-path ../roomkit-examples/rust/tools/Cargo.toml --locked --example view_image` checks native image preparation.
`make roomkit-check` runs `adapters/roomkit/tests/image.rs`, which drives the Rust
adapter through a kit, with a mock model that sees and one that does not.
`python ../roomkit-examples/python/tools/vision/roomkit_image.py` checks actual multimodal delivery with a
scripted provider; it makes no visual-recognition claim. With the vLLM extra
installed, `OPENAI_BASE_URL`, `OPENAI_MODEL` and optionally `OPENAI_API_KEY` set,
add `--live` to ask a vision model to describe a synthetic image. Its contents
are not given in the prompt; the host prints a reference afterward for comparison.

[Documentation index](README.md) · [Project overview](../README.md)
