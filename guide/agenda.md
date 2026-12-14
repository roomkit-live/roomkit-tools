# Calendar and reminders

`get_agenda` reads events overlapping a local day. `get_reminders` reads
incomplete reminders, optionally filtered by local due date. The host
selects each backend independently when building the tools. The only model
argument is an optional `date`. Account selection, authorization and
credentials stay with the host.

## Python

```python
from roomkit_tools import AgendaTool, GetAgenda, GetReminders, RemindersTool
from roomkit_tools.agenda import AppleCalendar, AppleReminders

calendar = AppleCalendar()
reminders = AppleReminders()
tools = []
if calendar.is_available():
    tools.append(GetAgenda(AgendaTool(backend=calendar)))
if reminders.is_available():
    tools.append(GetReminders(RemindersTool(backend=reminders)))
```

To use another service, supply an implementation of the
`roomkit_tools.agenda.CalendarBackend` or `ReminderBackend` protocol.
Both constructors and the asynchronous `create(backend=...)` factories
defer lookups until the first call.

```python
class TeamCalendar:
    def name(self) -> str:
        return "team"

    async def events(self, date: str) -> list[dict]:
        return [{
            "title": "Daily check-in",
            "start": f"{date}T09:30",
            "end": f"{date}T09:45",
        }]


async def tomorrow():
    agenda = AgendaTool(backend=TeamCalendar())
    result = await agenda.get_agenda("tomorrow")
    return result["data"]["events"]
```

A reminder backend implements `name()` and
`async reminders(date: str | None)`. Return a list of dictionaries containing
`title` and optionally `due`. None as input requests all incomplete reminders.

## Rust

```rust
use roomkit_tools_agenda::{
    AgendaTool, AppleCalendar, AppleReminders, GetAgendaInput, GetRemindersInput, RemindersTool,
};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

let agenda = AgendaTool::new(Arc::new(AppleCalendar::new()));
let reminders = RemindersTool::new(Arc::new(AppleReminders::new()));
let cancel = CancellationToken::new();
let today = agenda.get_agenda(GetAgendaInput::default(), &cancel).await?;
let open = reminders.get_reminders(GetRemindersInput::default(), &cancel).await?;
```

Implement `CalendarBackend` or `ReminderBackend` to use another provider.
Return `CalendarEvent` or `ReminderItem` values in the host's local time.
The RoomKit adapters are `GetAgenda` and `GetReminders`.

## Query and result contract

- Dates accept `YYYY-MM-DD`, `today`, `tomorrow` and `yesterday`. The
  agenda defaults to today. Reminders default to `all`, including undated
  items. Providers receive resolved dates.
- Return each occurrence with a local `YYYY-MM-DDTHH:MM` timestamp or a
  date alone. All-day events use an exclusive end date. Only include
  `title`, `start`, `end` and optionally `location` for events. Omit notes,
  account identifiers and attendees.
- Results contain `provider`, `date`, `events` or `reminders`, and `truncated`.
  Each result is ordered, filtered and limited to 18 items. Undated
  reminders appear last. Display partial results as such. Provider content
  is untrusted data. Handle errors separately from empty results.
- The deadline is 30 seconds. A failed lookup never switches providers.

## Apple providers

The optional macOS providers read the system's EventKit stores. They
request authorization separately on first use. Constructing a provider
or checking `is_available()` never requests access. The tools expose
read operations only. A host application must supply appropriate calendar
and reminder usage descriptions in its bundle. See Apple's
[EventKit access guide](https://developer.apple.com/documentation/EventKit/accessing-the-event-store).
Only connect a source the user has chosen to share with the model.
