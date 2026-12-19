# RoomKit Tools examples

All 51 programs now live in [roomkit-examples](https://github.com/roomkit-live/roomkit-examples).
The [migration table](https://github.com/roomkit-live/roomkit-examples/blob/main/MIGRATION.md) maps the old filenames to their
new locations. To try one locally, run either command from the root of
`roomkit-tools` with a sibling checkout of the catalogue.
If needed, clone it once with
`git clone https://github.com/roomkit-live/roomkit-examples ../roomkit-examples`.

```sh
(cd ../roomkit-examples/python && uv run --locked --extra tools python -m tools.files.roomkit_read)
(cd ../roomkit-examples/rust/tools && cargo run --locked --example read_file)
```

These two scenarios need no credentials. Python uses uv and Python 3.12+.
Rust uses Cargo and Rust 1.94+. For a different scenario, check the notes
about live services, devices and permissions before running it.

| Language | Topic | Programs |
| --- | --- | --- |
| Python | Desktop | [desktop_context](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/inspection/desktop_context.py), [network_events](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/inspection/network_events.py), [roomkit_native_actions](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/native/roomkit_native_actions.py), [roomkit_native_window](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/native/roomkit_native_window.py), [roomkit_voice_browser](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/native/roomkit_voice_browser.py), [roomkit_travel](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/ui/roomkit_travel.py), [roomkit_ui](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/ui/roomkit_ui.py) |
| Python | Orchestration | [roomkit_agents](https://github.com/roomkit-live/roomkit-examples/blob/main/python/orchestration/tools/roomkit_agents.py), [roomkit_automations](https://github.com/roomkit-live/roomkit-examples/blob/main/python/orchestration/tools/roomkit_automations.py), [roomkit_background](https://github.com/roomkit-live/roomkit-examples/blob/main/python/orchestration/tools/roomkit_background.py), [roomkit_delegate](https://github.com/roomkit-live/roomkit-examples/blob/main/python/orchestration/tools/roomkit_delegate.py), [roomkit_event_sources](https://github.com/roomkit-live/roomkit-examples/blob/main/python/orchestration/tools/roomkit_event_sources.py), [roomkit_plans](https://github.com/roomkit-live/roomkit-examples/blob/main/python/orchestration/tools/roomkit_plans.py) |
| Python | Telephony | [roomkit_sip_loopback](https://github.com/roomkit-live/roomkit-examples/blob/main/python/telephony/tools/roomkit_sip_loopback.py), [telephony_controls](https://github.com/roomkit-live/roomkit-examples/blob/main/python/telephony/tools/telephony_controls.py) |
| Python | Tools | [discover_files](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/files/discover_files.py), [edit_file](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/files/edit_file.py), [patch_files](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/files/patch_files.py), [roomkit_code](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/files/roomkit_code.py), [roomkit_docs](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/files/roomkit_docs.py), [roomkit_outline](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/files/roomkit_outline.py), [roomkit_read](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/files/roomkit_read.py), [roomkit_job_ends](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/processes/roomkit_job_ends.py), [roomkit_output](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/processes/roomkit_output.py), [roomkit_shell_background](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/processes/roomkit_shell_background.py), [run_process](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/processes/run_process.py), [run_shell](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/processes/run_shell.py), [roomkit_image](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/vision/roomkit_image.py), [roomkit_ocr](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/vision/roomkit_ocr.py), [roomkit_search](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/web/roomkit_search.py), [roomkit_web](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/web/roomkit_web.py) |
| Rust | Desktop | [desktop_reports](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/desktop/desktop_reports.rs), [native_window](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/desktop/native_window.rs) |
| Rust | Files | [discover_files](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/files/discover_files.rs), [documentation](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/files/documentation.rs), [edit_orders](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/files/edit_orders.rs), [outline_code](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/files/outline_code.rs), [patch_hours](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/files/patch_hours.rs), [read_file](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/files/read_file.rs), [read_pdf](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/files/read_pdf.rs) |
| Rust | Planning | [plan_progress](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/planning/plan_progress.rs) |
| Rust | Processes | [job_ends](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/processes/job_ends.rs), [process_session](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/processes/process_session.rs), [read_output](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/processes/read_output.rs), [shell_background](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/processes/shell_background.rs), [shell_command](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/processes/shell_command.rs) |
| Rust | Vision | [ocr_llama](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/vision/ocr_llama.rs), [ocr_rusto](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/vision/ocr_rusto.rs), [view_image](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/vision/view_image.rs) |
| Rust | Web | [fetch_page](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/web/fetch_page.rs), [search_web](https://github.com/roomkit-live/roomkit-examples/blob/main/rust/tools/web/search_web.rs) |

Run commands below from the `roomkit-tools` root, with the package installed in the
active Python environment. See [installation](../guide/installation.md).
Examples use temporary files and clean them up; shell examples still run with
host permissions.

## Start small

| Example | Command | What it demonstrates |
| --- | --- | --- |
| Standalone filesystem | `python ../roomkit-examples/python/tools/files/discover_files.py` | List, glob, grep and read with actual Rust tools |
| RoomKit read | `python ../roomkit-examples/python/tools/files/roomkit_read.py` | A full RoomKit conversation with one selected tool |
| [Agent-composed UI](../guide/ui.md) | `python ../roomkit-examples/python/desktop/ui/roomkit_ui.py` | A scripted or live agent builds a native Qt view. Each button starts another RoomKit turn. Requires PySide6 Essentials and qasync. |
| [Travel by voice](../guide/ui.md#plan-a-trip-by-voice) | `python ../roomkit-examples/python/desktop/ui/roomkit_travel.py --live` | A French travel agent builds photo cards and an itinerary. Reply by voice, click or keyboard. Use `--test` for an offline check. |
| [Travel with Gemini Live Duplex](../guide/ui.md#gemini-live-duplex) | `python ../roomkit-examples/python/desktop/ui/roomkit_travel.py --gemini` | Talk while Gemini speaks or updates the photo cards. Use `--test-gemini` to try the protocol offline without a key or audio devices. |
| Delegated read | `python ../roomkit-examples/python/orchestration/tools/roomkit_delegate.py` | A principal delegates to a researcher and receives its report |
| Native window, macOS | `python ../roomkit-examples/python/desktop/native/roomkit_native_window.py --demo` | Swift opens a test window. A scripted RoomKit agent reads it with the Rust backend. Add `--screenshot` for a PNG or replace `--demo` with `--title 'Calculator'` for an existing window. |
| Native actions, macOS | `python ../roomkit-examples/python/desktop/native/roomkit_native_actions.py --agent --pointer` | Watch a local RoomKit agent copy and verify a randomized order number, then test pointer events and interruption. Omit `--agent` for the Unicode and protected-field checks. [Animated preview](../guide/assets/native-cursor.gif) · [Permissions and options](../crates/roomkit-tools-computer-use/README.md#run-from-the-repository-root) |
| Voice and browser, macOS | `python ../roomkit-examples/python/desktop/native/roomkit_voice_browser.py --mic` | Ask in French for RoomKit Live. A local agent checks the Google link and the destination before announcing arrival and reading the site. [Setup, test audio and direct mode](../crates/roomkit-tools-computer-use/README.md#ask-for-roomkit-live-in-french) |
| Native window, Rust | `cargo run --manifest-path ../roomkit-examples/rust/tools/Cargo.toml --locked --features native --example native_window -- 'Calculator'` | Inspect an exact window title. Add `--grid` for a labelled capture. See [permissions](../crates/roomkit-tools-computer-use/README.md). |
| Image viewing | `python ../roomkit-examples/python/tools/vision/roomkit_image.py` | Actual image parts reach the model context |

Standalone examples need only `roomkit-tools`. RoomKit examples need the
`[roomkit]` extra. Their default providers are scripted: tools and RoomKit run
for real, but model decisions are predetermined. Default runs need no external
service or credentials. The image example's scripted mode checks transport,
not visual recognition.

The interactive voice assistant for macOS has moved to OSKV. From the
OSKV directory, run `./oskv doctor` to check the installation and
`./oskv --help` to list desktop and browser modes.

## Standalone Python

On macOS, run the [desktop context example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/desktop/inspection/desktop_context.py) to print the
changes shared by the applications and domains you select. See the
[event sources guide](../guide/event-sources.md) for the command and fields.

| Command | Scope |
| --- | --- |
| `python ../roomkit-examples/python/tools/files/edit_file.py` | Create, read, revise and reject a stale edit |
| `python ../roomkit-examples/python/tools/files/patch_files.py` | Compare, preview and apply structured changes |
| `python ../roomkit-examples/python/tools/processes/run_shell.py` | Foreground execution, stdout/stderr and status |
| `python ../roomkit-examples/python/tools/processes/run_process.py` | Persistent stdin, exact bytes, EOF and cleanup |

## Use a live model

For examples exposing `--live`, install the vLLM provider extra and configure an
OpenAI-compatible server with tool calling enabled:

```sh
python -m pip install 'roomkit[vllm]>=0.123'
export OPENAI_BASE_URL=http://localhost:8000/v1
export OPENAI_MODEL=your-served-model
# Set OPENAI_API_KEY in your environment if your server requires authentication.
python ../roomkit-examples/python/tools/files/roomkit_read.py --live
```

The provider and model belong to the host. The native tool implementation is the
same in scripted and live modes. Image viewing requires a model accepting images:

```sh
python ../roomkit-examples/python/tools/vision/roomkit_image.py --live
```

The image contents are not included in the prompt. Compare the model's answer
with the reference printed afterward. Live-model claims alone do not validate a
tool call; examples inspect actual tool results.

## Coding and output workflows

| Command | Verification |
| --- | --- |
| `python ../roomkit-examples/python/tools/files/roomkit_code.py` | Reproduce a failing test, grep/read/edit/diff, then verify the correction independently |
| `python ../roomkit-examples/python/orchestration/tools/roomkit_automations.py` | [Scheduled briefing](../guide/automations.md) with fixture data. Use `--review` for local decisions or `--live` for a model conversation |
| `python ../roomkit-examples/python/orchestration/tools/roomkit_plans.py` | Scoped plan CRUD through RoomKit; `--live` for interactive chat and `/plans` for actual host state |
| `python ../roomkit-examples/python/tools/files/roomkit_outline.py` | Locate a method, read its range, edit with its revision and rerun tests |
| `python ../roomkit-examples/python/tools/processes/roomkit_output.py` | Retrieve an omitted diagnostic from an archived log without rerunning the command |
| `python ../roomkit-examples/python/orchestration/tools/roomkit_event_sources.py` | Attach a file event source and verify the report received by a mock agent |
| `python ../roomkit-examples/python/tools/processes/roomkit_job_ends.py` | The agent is told when its background process ends, and answers in a turn of its own |
| `python ../roomkit-examples/python/tools/processes/roomkit_shell_background.py` | A build outlives the shell's timeout and moves to the background; the agent is told when it ends and reads the rest |

Add `--live` for a configured model. `roomkit_code.py --chat` opens an interactive
session: `/start` sends the complete task once, `/check` verifies observed results,
and `quit` exits. Ordinary input is sent one line at a time. Do not paste a
multiline task as if it were one message. Use `--verbose` for full tool output.

These are focused validation scenarios, not a general coding-agent benchmark.
They can report an incomplete scenario when a live model skips a required step.

## Telephony on loopback

[[`roomkit_sip_loopback.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/telephony/tools/roomkit_sip_loopback.py)](https://github.com/roomkit-live/roomkit-examples/blob/main/python/telephony/tools/roomkit_sip_loopback.py) exercises a delegated call
between two local SIP endpoints. It checks two-way RTP, hangup and the report
sent back to the requesting chat. Both models are scripted. No telephone
service or microphone is used.

[[`telephony_controls.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/telephony/tools/telephony_controls.py)](https://github.com/roomkit-live/roomkit-examples/blob/main/python/telephony/tools/telephony_controls.py) uses three local SIP endpoints.
It checks DTMF reception at the peer, blind transfer to an answering or busy
destination, status and hangup. Both examples use the
[telephony tools](../guide/telephony.md) from the current checkout. Run from
the repository root with Rust, uv and Python 3.12. Both use the published
RoomKit SIP backend.

```sh
uv run --no-project --python 3.12 --refresh-package roomkit-tools --with . \
  --with 'roomkit[sip]==0.123.0' --with 'aiortp==0.8.0' --with numpy \
  python ../roomkit-examples/python/telephony/tools/roomkit_sip_loopback.py
uv run --no-project --python 3.12 --refresh-package roomkit-tools --with . \
  --with 'roomkit[sip]==0.123.0' --with 'aiosipua[rtp]==0.7.1' \
  --with 'aiortp==0.8.0' --with numpy python ../roomkit-examples/python/telephony/tools/telephony_controls.py
```

See the [feasibility study (French)](../guide/outbound-calls.fr.md) for
the local RoomKit Assistant integration.

## Web fetch and search

```sh
python ../roomkit-examples/python/tools/web/roomkit_web.py
python ../roomkit-examples/python/tools/web/roomkit_search.py
python ../roomkit-examples/python/tools/web/roomkit_search.py --service fixture-openai
```

Default runs use local HTTP fixtures and actual native requests. `--live` uses
your configured agent model while keeping local fixtures unless a real search
service is selected:

| Command suffix on [`roomkit_search.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/web/roomkit_search.py) | Search configuration |
| --- | --- |
| `--live --service exa` | Hosted Exa search; optional `EXA_API_KEY` |
| `--live --service ollama` | Hosted Ollama search; `OLLAMA_API_KEY` |
| `--live --service openai` | Responses web search; `OPENAI_SEARCH_API_KEY` and `OPENAI_SEARCH_MODEL` |

The example explicitly reads these variables. The library never discovers
credentials from the environment. Search credentials/model are separate from
the principal's `OPENAI_BASE_URL`, `OPENAI_MODEL` and `OPENAI_API_KEY`.
The search scenario requires fetching a URL actually returned by search, keeping
its query parameters. See the [web guide](../guide/web.md).

## Agent lifecycle

Start with [`roomkit_delegate.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/orchestration/tools/roomkit_delegate.py). Use [`roomkit_agents.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/orchestration/tools/roomkit_agents.py) to exercise more of the
[agent backend](../guide/agents.md):

```sh
python ../roomkit-examples/python/orchestration/tools/roomkit_agents.py
python ../roomkit-examples/python/orchestration/tools/roomkit_agents.py --dynamic
python ../roomkit-examples/python/orchestration/tools/roomkit_agents.py --dynamic --parallel
python ../roomkit-examples/python/orchestration/tools/roomkit_agents.py --live --dynamic --parallel
python ../roomkit-examples/python/orchestration/tools/roomkit_agents.py --chat --hold --dynamic
```

Static profiles and dynamic host resolution use the same tools. The parallel
scenario checks two instances, targeted steering, independent cancellation,
retained follow-up history and principal report delivery. Workers only read files.

In interactive mode, `/start researcher` and `/start reviewer` launch through
the host. `/list`, `/cancel [task_id]`, `/followup [agent_id] [task]`, and
`/send [agent_id] [message]` inspect or control actual instances. Ordinary messages
go to the principal, which can call the same tools. Prefer explicit IDs when
several instances exist.

`--hold` is a demonstration pause, not a stalled worker. `/release [agent_id]`
releases it; `/pause [agent_id]` arms a later read. Without an ID, those commands
affect all existing instances. `/check` verifies evidence and linked replies.
`/diagnostics` shows bounded public RoomKit response/error summaries without
replaying calls. A completed model turn does not by itself prove a useful answer;
empty/truncated outputs and missing completion events require separate inspection.
`quit` closes owned tasks and resources.

[`roomkit_background.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/orchestration/tools/roomkit_background.py) demonstrates RoomKit's built-in background tools, rather
than the portable agent facade. It supports scripted, `--live`, and
`--chat --hold` modes. Its worker selects `code_outline`, `grep` and `read` from
this package; RoomKit supplies the orchestration and relays results to the
principal. Use [`roomkit_agents.py`](https://github.com/roomkit-live/roomkit-examples/blob/main/python/orchestration/tools/roomkit_agents.py) for profiles, messages and same-agent follow-ups.

## Rust RoomKit conversation

Run `cargo run --manifest-path ../roomkit-examples/rust/tools/Cargo.toml --locked --features desktop --example desktop_reports`
to replay a typing observation and see the agent use it on the next question.
The [event sources guide](../guide/event-sources.md#rust-delivery) covers the live macOS option.

## Rust examples

Run `cargo run --manifest-path ../roomkit-examples/rust/tools/Cargo.toml --locked --example NAME`. All argument-free runs use temporary fixtures
and verify their outputs without RoomKit, a model or external credentials.

| Name | Capability |
| --- | --- |
| `read_file` | Paginated text reading; optionally accepts a local path |
| `discover_files` | List, glob and grep |
| `edit_orders` | Revision-aware creation and edits using generic sample data |
| `patch_hours` | Comparison, preview and structured patch application |
| `shell_command` | Bounded command output and status |
| `process_session` | Persistent process I/O and cleanup |
| `job_ends` | Told when a process and a shell command's background job end |
| `shell_background` | Shell commands run on as processes: started in the background, or moved there at their timeout |
| `read_output` | Archived output paging |
| `fetch_page` | Local HTTP redirect and Markdown conversion |
| `search_web` | Local search fixture; `--live` explicitly uses Exa |
| `documentation` | Catalogue discovery, literal search and revision-checked document lines |
| `plan_progress` | Create, read, update, list and delete a versioned plan |
| `outline_code` | Locate a method and read its source range |
| `view_image` | Prepare a PNG payload with bounded metadata |
| `read_pdf` | Document information, text and a table from a PDF |

[Documentation index](../guide/README.md) · [Project overview](../README.md)

## Optional OCR

After installing the RoomKit extra and provisioning local PP-OCRv6
models, run `python ../roomkit-examples/python/tools/vision/roomkit_ocr.py --models ./models --image
tests/fixtures/ocr/page.png` (on one line). This exercises real OCR through a
scripted RoomKit conversation. With a `llama-server` running Unlimited-OCR,
replace `--models ./models` with `--endpoint http://127.0.0.1:8080`; RustO is
then not needed. Add `--live` for the configured vLLM.
See [OCR](../guide/ocr.md); no model downloads occur in the example.

## Configured documentation

`python ../roomkit-examples/python/tools/files/roomkit_docs.py` verifies documentation discovery, search and
revision-checked reading through a scripted RoomKit conversation. Add `--live`
for one model request or `--chat` to continue with questions. The example's
configured file catalogue explains agent follow-ups and plan revisions; only
the three documentation tools are enabled. See [documentation tools](../guide/documentation.md).
