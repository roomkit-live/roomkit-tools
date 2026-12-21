# Apple Mail and Microsoft Graph

Create one session for each conversation and account. Discovery is local.
Select individual operations from the session's definitions. In Python,
each operation has a RoomKit adapter with a definition and a handler. In
Rust, the equivalent adapters implement `roomkit_ai::Tool`.

## Apple Mail on macOS

```python
from roomkit_tools import AppleMail, AppleMailTool

mail = AppleMail()
tools = []
if mail.is_available():
    tools = [AppleMailTool(mail, d["name"]) for d in mail.definitions()]
```

The first explicit read or `await mail.probe()` may trigger the system's
Automation prompt. The probe checks access to the combined Inbox of all
accounts configured in Mail and discards the count. A listing returns
headers only. Reading text requires an ID listed in the same session.

```python
page = await mail.call("apple_mail_list_messages", {"limit": 3})
for header in page["data"]["result"]:
    print(header["subject"])
```

The optional limit is 1 to 20. Pass a listed `message_id` to
`apple_mail_get_message` for up to 12,000 UTF-16 code units of text.
Check `truncated` on that message and `more_available` on listings.
There are no attachments or write operations.

## Microsoft Graph

Supply a trusted `GraphBackend` with two async methods. Bind it to a
single account and a fixed delegated Graph origin.

- `request(request)` receives a method and a path relative to
  `https://graph.microsoft.com/v1.0/me`, with optional query parameters
  under `params` and an optional JSON `body`. Check access before every
  request, including after a review. Add the bearer token in the host,
  request plain text for Outlook, disable redirects, bound response size
  and time, and return a decoded object. Use an empty object for an empty
  successful response. Raise a safe error on failure. Never replay a write.
- `approve(review)` presents the account, operation, arguments and verified
  current name to the user. Return true only for one explicit approval.
  Deleting a To Do list also deletes its tasks. Closing the review or
  timing out must leave the change unapproved.

```python
from roomkit_tools import MicrosoftGraph, MicrosoftGraphTool

def task_tools(backend):
    todo = MicrosoftGraph("todo", write=True, backend=backend)
    return [MicrosoftGraphTool(todo, d["name"]) for d in todo.definitions()]
```

Use `write=False` for read-only discovery and execution. The optional
`await todo.probe()` reads and discards a single sample. Each name starts
with `microsoft_`, followed by the service key, an underscore and the
operation. For example, use `microsoft_todo_list_task_lists`.

| Service | Reads | Additional operations when write access is enabled |
| --- | --- | --- |
| calendar | list_events | create_event |
| mail | list_messages, get_message | send_mail |
| contacts | list_contacts | create_contact |
| onedrive | list_files | create_folder |
| todo | list_task_lists, list_tasks | create_task_list, update_task_list, delete_task_list, create_task, update_task, delete_task |

The Rust crate exports `AppleMail`, `MicrosoftGraph` and `GraphBackend`.
Pass a cancellation token to each async Rust method. The same native code
constructs the request and controls approval order for both languages.
Use the structured `data` or the model-visible `text` in each result.
Treat returned email and other external content as untrusted data.
