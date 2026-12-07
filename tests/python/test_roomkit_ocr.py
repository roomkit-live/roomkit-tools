"""RoomKit selects only the requested OCR facade, with no engine dependency."""

import unittest

from roomkit.core.exceptions import ToolFailedError, UnservedToolCallError
from roomkit.tools.compose import extract_tools
from roomkit_helpers import served
from roomkit_tools import (
    Ocr,
    OcrTool,
)
from test_ocr import IMAGES, Backend, block


class RoomKitOcrTests(unittest.IsolatedAsyncioTestCase):
    async def test_schema_result_and_tool_selection(self):
        backend = Backend([block("first"), block("second")])
        definitions, handler = extract_tools([Ocr(await OcrTool.create(IMAGES, backend=backend))])
        self.assertEqual([d.name for d in definitions], ["ocr"])
        self.assertEqual(definitions[0].parameters, OcrTool.definition()["input_schema"])
        _, data = await served(handler, "ocr", {"path": "page.png"})
        self.assertEqual(data["text"], "first\nsecond")
        self.assertEqual(len(backend.images), 1)
        with self.assertRaises(UnservedToolCallError):
            await handler("read", {"path": "page.png"})

    async def test_limits_set_on_the_tool_bound_the_call(self):
        backend = Backend([block("first"), block("second")])
        _, handler = extract_tools(
            [Ocr(await OcrTool.create(IMAGES, backend=backend, max_blocks=1))]
        )
        _, data = await served(handler, "ocr", {"path": "page.png"})
        self.assertEqual((data["text"], data["omitted_blocks"]), ("first", 1))
        for limit in ["max_file_bytes", "max_dimension", "max_pixels", "max_decode_bytes"]:
            tool = Ocr(await OcrTool.create(IMAGES, backend=backend, **{limit: 1}))
            with self.subTest(limit=limit), self.assertRaises(ToolFailedError):
                await tool.handler("ocr", {"path": "page.png"})
        self.assertEqual(len(backend.images), 1)


if __name__ == "__main__":
    unittest.main()
