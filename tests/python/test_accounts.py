"""No real Microsoft credentials or Mail access, including on macOS."""

import asyncio
import unittest

from roomkit_tools import (
    AccessRefusedError,
    AppleMail,
    AppleMailTool,
    InvalidInputError,
    MicrosoftGraph,
    MicrosoftGraphTool,
)


class Host:
    def __init__(self):
        self.requests = []
        self.reviews = []
        self.allow = False

    async def request(self, request):
        self.requests.append(request)
        if request["method"] == "GET":
            return {"id": "t", "title": "Schedule venue", "secret": "unused"}
        return {"id": "t"}

    async def approve(self, review):
        self.reviews.append(review)
        return self.allow


class AccountTests(unittest.IsolatedAsyncioTestCase):
    async def test_apple_mail_has_no_write_and_rejects_unlisted_ids(self):
        session = AppleMail()
        headers, body = [AppleMailTool(session, d["name"]) for d in session.definitions()]
        self.assertEqual(headers.definition["name"], "apple_mail_list_messages")
        self.assertEqual(body.definition["name"], "apple_mail_get_message")
        with self.assertRaises(ValueError):
            AppleMailTool(session, "apple_mail_delete_message")
        with self.assertRaises(AccessRefusedError):
            await session.call(body.definition["name"], {"message_id": "1"})
        with self.assertRaises(InvalidInputError):
            await session.call(headers.definition["name"], {"limit": True})

    async def test_graph_uses_the_same_contract_in_both_apis(self):
        host = Host()
        name = "microsoft_todo_update_task"
        change = {"task_id": "t", "list_id": "x+", "status": "completed"}
        with self.assertRaises(ValueError):
            MicrosoftGraphTool(MicrosoftGraph("todo", False, host), name)
        graph = MicrosoftGraph("todo", True, host)
        adapter = MicrosoftGraphTool(graph, name)
        self.assertTrue(adapter.definition["changes_state"])
        self.assertEqual(host.requests, [])
        with self.assertRaises(AccessRefusedError):
            await graph.call(name, change)
        self.assertEqual(host.reviews[0]["current_name"], "Schedule venue")
        self.assertNotIn("secret", str(host.reviews))
        host.allow = True
        outcome = await graph.call(name, change)
        self.assertEqual(outcome["data"], {"id": "t", "result": "Updated"})
        self.assertEqual([r["method"] for r in host.requests], ["GET", "GET", "PATCH"])
        self.assertEqual(host.requests[-1]["path"], "/todo/lists/x%2B/tasks/t")
        self.assertEqual(host.requests[-1]["body"], {"status": "completed"})

    async def test_cancel_review_never_sends(self):
        host = Host()
        started = asyncio.Event()

        async def pending(review):
            started.set()
            await asyncio.Future()

        host.approve = pending
        graph = MicrosoftGraph("todo", True, host)
        call = asyncio.create_task(
            graph.call("microsoft_todo_delete_task", {"task_id": "t", "list_id": "l"})
        )
        await asyncio.wait_for(started.wait(), 2)
        call.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await call
        self.assertEqual([r["method"] for r in host.requests], ["GET"])


if __name__ == "__main__":
    unittest.main()
