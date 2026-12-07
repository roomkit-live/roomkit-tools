"""RoomKit selects PDF reading: the model reads the pages, the host the data."""

import unittest

from roomkit.core.exceptions import ToolRefusedError, UnservedToolCallError
from roomkit.tools.compose import extract_tools
from roomkit_helpers import served
from roomkit_tools import PdfRead, PdfReadTool
from test_pdf import DOCUMENTS, TABLE


class RoomKitPdfTests(unittest.IsolatedAsyncioTestCase):
    async def test_schema_pages_and_declined_calls(self):
        definitions, handler = extract_tools([PdfRead(await PdfReadTool.create(DOCUMENTS))])
        self.assertEqual([d.name for d in definitions], ["pdf_read"])
        self.assertEqual(definitions[0].parameters, PdfReadTool.definition()["input_schema"])
        arguments = {"path": "report.pdf", "offset": 2, "limit": 1}
        text, data = await served(handler, "pdf_read", arguments)
        self.assertIn(TABLE, text)
        self.assertIn("next_offset=3", text)
        self.assertEqual(data["pages"][0]["text"], TABLE)
        with self.assertRaises(ToolRefusedError):
            await handler("pdf_read", {"path": "report.pdf", "ocr": True})
        with self.assertRaises(UnservedToolCallError):
            await handler("read", arguments)


if __name__ == "__main__":
    unittest.main()
