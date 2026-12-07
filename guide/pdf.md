# PDF documents

`pdf_read` reads a local PDF page by page: its text, its page count and what it
says about itself (title, author, dates). Documents are read with
[sealwax](https://github.com/sealwax/sealwax), which is part of the package: no
Python PDF library or external program is needed.

```python
from roomkit import AIChannel
from roomkit_tools import PdfRead, PdfReadTool

agent = AIChannel(
    "assistant",
    provider=provider,  # Your configured RoomKit AI provider.
    tools=[PdfRead(await PdfReadTool.create("./documents"))],
)
```

Without RoomKit, inside an async function:

```python
from roomkit_tools import PdfReadTool

tool = await PdfReadTool.create("./documents")
result = await tool.read("report.pdf", offset=1, limit=5)
print(result["data"]["page_count"], result["data"]["info"]["title"])
for page in result["data"]["pages"]:
    print(page["number"], page["source"], page["text"])
```

Rust hosts use `PdfReadTool::new(root).await?`, optionally `with_limits(...)`,
then `read(PdfReadInput::new(path), &cancel).await?`. The RoomKit Rust adapter
exposes `PdfRead` behind its optional `pdf` feature.

## What a call returns

A call returns complete pages from `offset` (from 1), and `next_offset` while
pages remain. Text follows the order in which the document draws it, which is
usually the reading order. An empty line separates blocks, and tabs separate the
cells of a table's row. Filled form fields and notes shown on the page are
included.

Each page has a `source`:

| `source` | Text |
| --- | --- |
| `document` | The document's own, including the hidden text layer of a scan that already went through OCR |
| `ocr` | Recognized by the host's backend, possibly with errors |
| `none` | None: a blank page, or a scan when the host has no backend |

The document information is copied as written. Nothing checks it, and it is often
missing or out of date.

A page that fails after others were read ends the call before it, so those pages
are not lost. The next call starts at that page and reports the failure; a later
`offset` reads past it.

## Scanned pages

Give the tool an [OCR backend](ocr.md), which it may share with `ocr`:

```python
from roomkit_tools import LlamaOcr, PdfReadTool

backend = LlamaOcr("http://127.0.0.1:8080")  # Or RustoOcr("./models").
tool = await PdfReadTool.create("./documents", ocr_backend=backend)
```

In Rust, call `with_ocr_backend(backend)?` with the same `Arc<dyn OcrBackend>` as
for `OcrTool`.

Only the pages without text are rendered, at 200 pixels per inch, and sent to the
backend; blank ones are not. A scan can also carry a little text of its own, such
as the stamp of a signing service, or a wrong text layer. The model then calls
again with `ocr` set to true, which recognizes the requested pages whatever text
they have.

## Limits

| Host limit | Default | Bounds |
| --- | --- | --- |
| `max_file_bytes` | 64 MiB | The file, read whole |
| `max_pages` | 20 | Pages returned by a call |
| `max_output_bytes` | 50 KiB | Page text returned by a call; a page that does not fit is left to the next one |
| `max_ocr_pages` | 4 | Pages recognized by a call |
| `max_render_pixels` | 16,000,000 | A page rendered for recognition; a larger page is rendered at a lower resolution |
| `max_image_pixels` | 80,000,000 | An image decoded to render its page |
| `default_timeout_ms`, `max_timeout_ms` | 60 s, 300 s | A call, waiting and recognition included |

A tool runs two calls at a time. sealwax also bounds what a page may cost to draw
and what its streams decompress to, before interpreting it. These bounds are not a
memory quota: rendering a page built to be expensive can take about 1 GB. For
documents from anyone, run the host in a process or container with a memory limit.

Password-protected files are refused, as are damaged ones that cannot be repaired
or have lost pages. A file that only restricts printing or copying opens. The tool
does not return images, links, outlines or attachments, and writes nothing.

[Documentation index](README.md) · [Project overview](../README.md)
