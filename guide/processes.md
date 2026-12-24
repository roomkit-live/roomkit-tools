# Commands, processes and output archives

Python snippets with `await` belong inside an async function. RoomKit fragments
assume an existing configured provider.

## Foreground commands

Execute a foreground command:

```python
from roomkit_tools import ShellTool

shell = await ShellTool.create("./workspace")
result = await shell.shell("printf ready; printf warning >&2; exit 7", timeout_ms=1000)
print(result["data"]["stdout"]["text"])  # ready
print(result["data"]["stderr"]["text"])  # warning
print(result["data"]["exit_code"])       # 7: a command result, not a tool error.
```

`Shell(await ShellTool.create(root))` is the RoomKit form. The standalone method is
`ShellTool.shell(command, *, cwd=None, timeout_ms=None, run_in_background=False)`,
its arguments after `command` keyword-only (`run_in_background` is described in
[Shell commands in the background](#shell-commands-in-the-background));
`.call(arguments)` accepts the Rust schema. The root and per-call cwd select the initial working directory,
which results name relative to the root (`.` for the root itself), as a job's
status does: the model never sees the host's path.
Commands run with `/bin/sh -c` and the host's permissions, and can access paths
outside the root. This is not a sandbox. Passing a `Workspace` supplies its path
only; shell writes do not share the filesystem mutation lock. There is no login
shell, PTY, interactive stdin or persistent session; stdin receives EOF. Each
command leads a new Unix session with no controlling terminal: a program that
opens `/dev/tty` gets an error instead of writing into the host's terminal or
waiting on it.

Commands do not inherit the host's whole environment. They receive the host
variables named in `inherit_env` that are set when the command starts, then the
explicit `env` values, which replace inherited ones of the same name:

```python
from roomkit_tools import DEFAULT_INHERITED_ENV, ShellTool

shell = await ShellTool.create(
    "./workspace",
    inherit_env=(*DEFAULT_INHERITED_ENV, "CARGO_HOME"),  # Pass one more host variable.
    env={"CI": "true"},                                  # Set a value for every command.
)
```

`DEFAULT_INHERITED_ENV` is `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `LANG`,
`LC_ALL`, `LC_CTYPE`, `TZ` and `TMPDIR`; credentials such as API keys in the
host's environment do not reach commands unless listed. `ShellTool.create` and
`ProcessSession` take the same two options and check them when constructed:
a name must be nonempty without `=` or NUL and a value must not contain NUL,
otherwise `InvalidInputError`. Rust hosts pass a `CommandEnv` with the same
`inherit_env` and `env` fields to `ShellTool::with_env` or `ProcessSession::with_env`.

Host constructor bounds are `max_command_bytes` (16 KiB), `max_output_bytes`
(32 KiB raw bytes per stream), `default_timeout_ms` (10,000) and `max_timeout_ms`
(120,000). A longer command is refused with its size, the limit and the way
out: `command is 20034 bytes, over the host limit of 16384: write the script to
a file, then run it`. All must be positive; default timeout cannot exceed the maximum,
and the maximum cannot exceed 24 hours. `keep_background_jobs` (default false)
leaves the background jobs of a command whose shell exits on its own running,
for a host whose agent starts a server that must outlive the call; a job still
holding the command's pipes then writes to a drainer that discards its output
and outlives the host, so its writes never fail. A requested runtime above the maximum
is refused with `InvalidInputError`, whose message gives the maximum, before
anything runs; with a process session, it also points to `run_in_background`.
With `background_on_timeout`, it is capped to the maximum instead, and the
result's text says so: `timeout_ms 300000 capped to the host maximum of
120000 ms`. The runtime starts after spawn, excluding path resolution;
termination/reaping may extend total elapsed time.

The result preserves separate stdout/stderr, exit code or signal, effective
timeout and `timed_out`. Each stream retains its most recent output, where a
command reports how it ended, while continuing to drain, with `total_bytes`,
`omitted_bytes` and `truncated`. Text uses lossy
UTF-8; replacement characters, omission markers and metadata are additional to
the raw retention bound. `output_complete` reports whether both pipes reached
EOF; false means capture stopped early. Nonzero exits and timeouts are normal
tool results; timeouts retain the output captured before termination.

Timeout, cancellation and normal shell exit stop the Unix process group and
reap the direct child; with `keep_background_jobs`, a normal shell exit leaves
the group's background jobs running. Processes that deliberately leave that group are outside
this cleanup mechanism, as are members the host cannot signal, such as ones left
running under other credentials (`sudo -b`); the command's exit status and
output are still returned. A shell that itself runs under other credentials,
as when the shell is replaced by `sudo` (`sudo sleep 600`), cannot be stopped
either: after a timeout or cancellation the call waits 250 ms for it to exit,
then returns and leaves it running. Such a timed-out result has `exit_code` and
`signal` both null and `output_complete` false.

Stopping a group sends SIGKILL to every member at once: there is no SIGTERM
grace period, so a command cannot save state or remove its own temporary files
when stopped. Cancelling a Python task raises `CancelledError` and requests
cleanup in the owned Rust worker; cleanup can finish after that exception is
delivered. Keep the host process/native runtime alive for cleanup;
already-performed effects are not rolled back. Linux is validated;
[Windows](#windows) differs as described below.
See [the standalone shell example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/processes/run_shell.py):
`.venv/bin/python ../roomkit-examples/python/tools/processes/run_shell.py`.

### Windows

Commands run in the `sh` of [Git for Windows](https://git-scm.com/download/win),
so that an agent writes the same commands on every system. It is found from the
`git` of the host's `PATH`, then where its installers put it (Program Files, the
user's programs, Scoop); any other `sh.exe` of that `PATH` serves otherwise.
Without one, a call raises the unsupported-resource error and says what to
install. The shell of WSL is never used: its commands would run in Linux.

- A command has a console of its own that is never shown. A program that asks a
  question there waits until the timeout.
- A command and everything it starts are in one job object, which a timeout, a
  cancellation, a stop or a normal shell exit ends. No process leaves it by
  itself, not even with `setsid`. What Windows starts on a command's behalf, a
  service or an elevated program, is outside.
- If the host itself ends abruptly, its commands end with it, except the jobs
  it kept or detached.
- Windows has no signals: `signal` is always null, and so is the `exit_code` of
  a command that was stopped.
- A command is limited to 32,000 characters, whatever `max_command_bytes` says.
- `DEFAULT_INHERITED_ENV` also names the variables of the system's and the
  user's folders, such as `SYSTEMROOT`, `TEMP`, `USERPROFILE` and
  `PROGRAMFILES`. `SYSTEMROOT` is always passed: many programs do not start
  without it.

## Persistent processes

For commands that must remain alive across calls, share an explicit session:

```python
from roomkit import AIChannel
from roomkit_tools import (
    ProcessSession, ProcessStart, ProcessStatus, ProcessRead, ProcessWrite, ProcessStop,
)

# Inside an async function; keep this scope alive for the conversation.
async with ProcessSession(root="./workspace") as processes:
    agent = AIChannel(
        "agent",
        provider=provider,
        tools=[
            ProcessStart(processes), ProcessStatus(processes), ProcessRead(processes),
            ProcessWrite(processes), ProcessStop(processes),
        ],
    )
    # Register the agent and run the conversation here, closing RoomKit before
    # leaving this scope. Only the selected tools are exposed.
```

`ProcessSession` owns a distinct Rust session. Every job belongs to one owner, a
trusted string the host supplies and model arguments never select. Each RoomKit
process tool call belongs to the owner of the current room and acting AI
channel, `roomkit_owner(room_id, channel_id)`: compact JSON of the two IDs, the
key the RoomKit Rust adapter's `roomkit_owner` also returns. One session can
serve several rooms and agents: none can list, read, write or stop another's
jobs. A handler called outside a RoomKit tool call is refused. IDs such as `p1`
are sequential record identifiers, not OS PIDs or secrets, and can coincide
across sessions. There is no global registry or cross-session quota. Passing a
`Workspace` supplies only its path; processes do not acquire the filesystem
mutation lock or run in a sandbox.

Standalone callers use `await processes.start("cat")`, `.status(process_id)`,
`.read(process_id, stdout_offset=0, stderr_offset=0, max_bytes=None, wait_ms=None)`,
`.write(process_id, "Hello\n", close_stdin=False)` and `.stop(process_id, forget=True)`.
All return the existing Rust `data`/`text` dictionaries. `.call(name, arguments)`
and `.definition(name)` expose each `process_*` contract and its derived schemas.
Each of these methods takes `owner=`. Without it, the methods share one
standalone owner, apart from every named owner (`"default"` included), and do
not see the jobs of RoomKit tool calls; the host reaches an agent's jobs in a
room with `owner=roomkit_owner(room_id, channel_id)`. An owner is 1 to 1,024
UTF-8 bytes (`InvalidInputError` otherwise). As in Rust,
`await processes.close_owner(owner)` (`None` for the standalone owner) stops
that owner's jobs and releases their records and quota, with the same
two-second wait and `True`/`False` result as `close()`, while the session
stays open for every owner, that one included.
`status()` lists retained jobs, including completed ones, under `processes`
(`{"processes": [...]}`, one entry for a named job). `start` returns an ID
with open stdin, not proof of command completion; its text says how long the
job may run (`p1 started; stopped after 300000 ms unless it ends first; use
process_read for output`), as does that of a shell command started with
`run_in_background`. Commands use `/bin/sh -c`
with the same host permissions, environment options, initial-cwd boundary and
new session without a terminal as shell.

`read` observes available output without consuming it or sending
EOF. Use each stream's `next_offset` separately: an offset past its stream's
end is refused with that end (`stderr_offset 5 is past stderr's end 2; each
stream has its own next_offset`). Empty output while running
means nothing new is available yet. The journal retains the most recent bytes;
`omitted_bytes` reports data already evicted. With `wait_ms`, a read first
waits, up to that many milliseconds capped by `max_wait_ms`, until the job ends
or writes past the given offsets, so a build is awaited in one call rather
than polled; the page then says whether it is still running. Keep
`max_wait_ms` below the host's tool-call timeout (RoomKit's default is
30 seconds). Concatenate the raw `bytes` arrays
before decoding UTF-8 split across pages; each page's `text` is a lossy view.
`write` sends exactly the supplied UTF-8 bytes, including only explicitly supplied
newlines. Inspect `complete`, `bytes_written`, `stdin_closed` and `error`: timeout,
cancellation or exit can leave a partial write. Accepted bytes do not prove the
child consumed them. Send EOF explicitly with `close_stdin=True` when requested.

| Session constructor option | Default |
| --- | --- |
| `inherit_env` / `env` | `DEFAULT_INHERITED_ENV` / no explicit values |
| `max_processes` / `max_processes_per_owner` | 32 / 8 retained jobs, in the whole session / per room and agent (or for the standalone owner) |
| `max_command_bytes` | 16 KiB UTF-8 |
| `max_output_bytes` | 1 MiB recent raw bytes per stream per job |
| `max_read_bytes` | 16 KiB per stream per call |
| `max_write_bytes` | 64 KiB UTF-8 per call |
| `write_timeout_ms` | 1,000 ms |
| `default_timeout_ms` / `max_timeout_ms` | 300,000 / 3,600,000 ms process lifetime |
| `max_wait_ms` | 20,000 ms longest read wait; a longer `wait_ms` is capped |

All bounds must be positive. Per-owner quota cannot exceed total quota, the
write deadline cannot exceed 60 seconds, and default lifetime cannot exceed
the maximum (at most 24 hours). A requested lifetime above the maximum is
refused with `InvalidInputError`, whose message gives the maximum.
Completed jobs retain output and count against the quotas until
`stop(..., forget=True)`, session shutdown, or a new job that needs their
room: at its owner's quota, a new job first releases the record of that owner
that finished first; at the session's quota, the record that finished first
whoever owns it, so finished jobs of other owners never keep a job from
starting. A running job is never released, and a released record's archives
stay in the output store until that store needs their room. Only when every
job of the owner still runs, or
every job of the session, is a start refused, in words that say which.
A record released at a quota or forgotten is refused to its owner as such
(`p1 was released: a finished process makes room at the quota or when
forgotten; its archives, if any, remain readable with output_read`); to any
other owner, and after `close_owner`, its ID reads as unknown.
`stop` sends SIGKILL to the Unix process group, or ends the job object on
Windows, at once, without a graceful phase, waits up to two seconds and reports `forgotten=False`
if cleanup is still pending. Lifetime expiry and `close()` stop jobs the same way.
A job whose shell runs under other credentials and refuses SIGKILL finishes
250 ms later with `end` `failed`, no exit code or signal, and the error
`process could not be stopped`; the command keeps running outside cleanup.

`await processes.detach()` closes the session the same way but leaves running
jobs running, for a host that exits while one must outlive it: their records
are released, and their output pipes go to drainers that discard what they
write and outlive the host. `await processes.close()` permanently closes the session, stops owned jobs and
waits up to two seconds: `True` means cleanup finished and records were released;
`False` means cleanup continues and the host can await `close()` again. Context
exit calls it and raises `ToolError` if cleanup remains pending. `.closed` means
shutdown was requested, not necessarily finished. The last session/tool reference
also requests cleanup on drop; prefer explicit context management and keep the
host/native runtime alive for cleanup. Escaped process groups and abrupt host
termination remain outside the cleanup guarantee.

Cancelling `read`, `status` or `write` does not terminate the job. A cancelled
start may have already spawned; recover its record with `status()` before retrying.
A cancelled write may have delivered bytes; do not blindly replay it. Once
issued, stop and close continue even if their Python awaiter is cancelled.
See [the standalone process example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/processes/run_process.py), which verifies
exact newline bytes, paged reads with open stdin, explicit EOF and normal exit:
`.venv/bin/python ../roomkit-examples/python/tools/processes/run_process.py`.

## Shell commands in the background

A shell given a process session runs commands on in the background as that
session's processes, under the caller's owner, so its process tools read, stop
and tell them like any other:

```python
shell = await ShellTool.create(
    "./workspace",
    processes=session,           # Rust: ShellTool::with_processes(session)
    background_on_timeout=True,  # Rust: ShellLimits::background_on_timeout
)
started = await shell.shell("npm run dev", run_in_background=True)
started["data"]["process_id"]    # "p1", returned at once
```

With `run_in_background`, the command starts as a process and the call returns
its `process_id` at once; `timeout_ms` is then its lifetime, within the
session's limits. With `background_on_timeout`, a command still running at its
foreground timeout is moved there instead of stopped, without losing or
repeating a byte: the result has what it wrote until then, `process_id`, null
`exit_code` and `signal`, and `timed_out` false; `process_read` gives the rest,
each stream from offset 0, as the result's text says. With an output store, a
stream the result cut short keeps its archive, closed `complete` at the move;
the process's own archives hold the rest. It runs on until the session's
maximum lifetime, counted from its start, which the result's text gives
(`stopped after 3600000 ms unless it ends first`). A move the session refuses, its quota held by running processes,
stops the command as before, and the result's text says why. Either way the command keeps the
shell's environment and directory, its stdin stays closed, and the session's
`ends()` tells its end. With `keep_background_jobs`, a moved command keeps
its background jobs as in the foreground: once its shell exits on its own,
the session's process ends `exited` and its jobs run on, followed by the
shell, whose `ends()` tells their end, `close()` stops them and `detach()`
lets them go; a job still holding the command's pipes writes to a drainer.
A moved command still running when the shell closes keeps no job: those it
leaves once its shell exits are stopped, and no end is told; after `detach()`
they run on.
`run_in_background` without a session, and
`background_on_timeout` without one, raise `InvalidInputError`. The shell
keeps its session alive; closing the shell leaves these processes to it. See
[the RoomKit example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/processes/roomkit_shell_background.py):
`.venv/bin/python ../roomkit-examples/python/tools/processes/roomkit_shell_background.py`.

## Told when a background job ends

A host learns that a job ended without polling it. `processes.ends()` and,
with `keep_background_jobs`, `shell.ends()` are async iterators (Rust
`Stream`s): each gives one dict per job that ended from the call on, whatever
its owner, with `owner`, `tool` (`process` or `shell`), `process_id`,
`command`, `cwd`, `end` (`exited`, `timed_out`, `stopped` or `failed`),
`exit_code`, `signal` and `elapsed_ms`. Call it before the jobs start: an end
before the call is not told. The iteration stops once the session or tool
closes; a detached job is let go, not ended, and is not told. `owner` is the
host's key: filter by it before telling anyone.

A shell command's background jobs are followed while their process group has a
member left, checked every 250 ms, and are told once, when the last one ends.
They are not the host's children, so `exit_code` and `signal` are null. A job
that leaves the group, such as a daemon (`setsid`), is not followed, nor on
Windows one that ends within 250 ms of its shell. The followed jobs stop with
`await shell.close()`, which tells them `stopped`, or are let go untold with
`await shell.detach()`; both refuse later commands.
Dropping the tool leaves them running, as before it followed them.

To tell RoomKit agents, run `notify_job_ends(kit, processes.ends())`, and one for
the shell's ends, in a task of their own. Each end of a job an agent started
through the process or shell adapters is told to that agent: the turn it is
running reads it at its next stop, and an idle agent gets it as an
instruction, which gives it a turn. A turn that ends before that stop (cut,
failed, or out of rounds) does not read the notice it took:

```text
Background process p1 (`sleep 0.5`) exited with code 0 after 504ms. Read its output with process_read.
```

A stop is not told: whoever stopped the job knows. See
[the RoomKit example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/processes/roomkit_job_ends.py):
`.venv/bin/python ../roomkit-examples/python/tools/processes/roomkit_job_ends.py`.

## Optional command output retention

Pass one host-owned `OutputStore` to the command tools that need disk copies.
Select `OutputRead` to let the agent retrieve bytes omitted from the memory preview;
select `OutputForget` only if the agent should also release completed logs.

```python
from roomkit import AIChannel, RoomKit
from roomkit_tools import OutputStore, OutputRead, OutputForget, Shell, ShellTool

async with OutputStore() as outputs, RoomKit() as kit:
    agent = AIChannel(
        "agent",
        provider=provider,
        tools=[
            Shell(await ShellTool.create("./workspace", outputs=outputs)),
            OutputRead(outputs),
            OutputForget(outputs),
        ],
    )
    kit.register_channel(agent)
    # Create/attach the room and run the conversation here.
```

For persistent jobs, use `async with ProcessSession(root, outputs=outputs)` inside
that store's context, then select the desired `Process*` tools. Close RoomKit and
the process session before the output store. Archives belong to the owner of
the command that produced them: in RoomKit, Python and Rust alike, the current
room and acting agent, `roomkit_owner(room_id, channel_id)`, so one store can
serve several conversations without them reading or forgetting each other's
logs. `Shell` with an output store, and `OutputRead`/`OutputForget`, refuse
calls outside a RoomKit tool call. Hosts supply trusted owner keys directly: the
store's `read`, `forget`, `list` and `call` methods take `owner=`, as in Rust,
and use one standalone owner without it. Owners and storage paths are not model
arguments.

Standalone Python uses the same Rust implementation:

```python
from roomkit_tools import OutputStore, ShellTool

async with OutputStore() as outputs:
    shell = await ShellTool.create("./workspace", outputs=outputs, max_output_bytes=16)
    result = await shell.shell("printf 'a longer diagnostic message'")
    archive = result["data"]["stdout"]["archive"]
    if archive["archive_id"] is not None:
        page = await outputs.read(archive["archive_id"], offset=0, max_bytes=4096)
        print(page["data"]["text"])
        print(page["data"]["archive"]["complete"])
        await outputs.forget(archive["archive_id"])
```

Without `outputs=`, command result shapes and memory retention are unchanged.
With it, a shell stream cut short has archive metadata, the full output being
in its archive: `archive_id`, `observed_bytes`,
`stored_bytes`, `eof`, `finished`, `complete` and `error`. The process forms are
`stdout_archive` and `stderr_archive` on its status. IDs identify streams in that
store, never arbitrary host files. stdout and stderr are separate; their global
ordering is not reconstructed. A shell stream kept whole has no archive: its
copy would hold nothing the result lacks, so it is released when the command
ends, unless the call was cancelled and returned no result. Persistent jobs
archive every stream. An ID may be absent when a record quota is full and no
archive can be released: at the owner's quota each of the owner's, at the
store's each of the store's, is still written by a running job or call.

`complete` means the source reached EOF (or, for a shell command moved to the
background, the move), the writer finished without errors, and every observed
byte was stored. It does not mean the command succeeded or
captured every possible descendant output: check command status and
`output_complete` separately. A timeout can still leave a complete copy of the
bytes captured before termination. An incomplete disk copy is a prefix, with
an explicit error such as `stream_limit`, `total_limit` or `write_failed`.

`output_read` returns raw `bytes`, display `text`, byte `offset`/`next_offset`,
`has_more` and the archive snapshot. Reads neither consume data, wait for more,
rerun commands nor close stdin. `has_more: false` describes only the current
stored prefix; it can grow while capture/writing continues. Concatenate raw
bytes before decoding Unicode; display text replaces invalid/split sequences.
Offsets past the stored prefix are invalid. Requests are capped by the host.
The JSON array and lossy text add representation overhead to the raw page bound.

| Host option | Default |
| --- | --- |
| `max_archives` / `max_archives_per_owner` | 64 / 16 retained streams, including empty and failed copies; a running shell command holds one per stream |
| `max_stream_bytes` | 8 MiB retained prefix per stream |
| `max_total_bytes` | 64 MiB shared stored/reserved bytes |
| `max_read_bytes` | 16 KiB raw bytes per page |
| `write_timeout_ms` | 1,000 ms to wait for queue capacity or final flush; maximum 60,000 ms |

All bounds are positive. A command normally creates two records. The bounded
writer queue holds at most eight 8 KiB chunks per stream, plus pending/in-flight
chunks. Disk I/O runs outside journal locks and async executor threads. Waiting
for queue capacity can slow capture up to the configured deadline; command
timeouts still apply. Quota, file creation, write or queue errors disable copying
with explicit metadata while pipe draining and bounded previews continue.
Reservations include queued bytes and stay charged after failed writes until
forget/close or eviction. At its owner's record quota, a new record first
releases that owner's oldest finished archives; at the store's quota, the
oldest finished archives whoever owns them, so the finished archives of other
owners never keep an output from being kept. One still being written is never
released: the most recent output is the one a model goes back to. Reading a
released ID is refused as for a forgotten one. There is no unlimited queue.

Completed logs survive process `forget` and `ProcessSession.close()`, until
forgotten, released at a quota or the store closes.
`output_forget` refuses active capture/writers, then invalidates the ID and frees
its reservation. The host's `await outputs.list(owner=None)` recovers an
owner's IDs, in creation order, after a cancelled command response.
`await outputs.close()` permanently refuses reads and new records, stops
writers and releases retained files; it does not stop commands.
It waits up to two seconds for writers; `False` means cleanup needs another
close attempt. An issued close continues if its Python awaiter is cancelled.
Already-issued filesystem work can outlive cancellation; last-reference cleanup
only requests shutdown. Keep the host runtime alive for explicit cleanup.

The store creates a private temporary directory (mode 0700) beneath an optional
host `parent` (default: system temporary directory in Python), using anonymous
files on Unix. On Windows the directory has the rights of its parent, and the
files are deleted when they are closed.
It is ephemeral: no fsync durability, restart recovery or export API is promised.
Linux is validated; this does not add a sandbox or PTY.

Run [the RoomKit log example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/processes/roomkit_output.py) with the installed package:

```sh
python ../roomkit-examples/python/tools/processes/roomkit_output.py
# With OPENAI_BASE_URL and OPENAI_MODEL already configured:
python ../roomkit-examples/python/tools/processes/roomkit_output.py --live
```

It verifies one real shell execution, a truncated preview and exact recovery of
a middle diagnostic through `output_read`. The default model is scripted; the
RoomKit loop, native tools, disk reads and verifier are real.

## Rust host observation

Subscribe with `ProcessSession::subscribe()` before calling `observe()`. The watch
receiver coalesces starts, completions, removal and shutdown; output chunks do not
produce notifications. Observations include the exact command, trusted owner key,
elapsed runtime (frozen on completion) and current status. This is a privileged
host API: filter owners before displaying jobs to a user. It does not change the
owner-scoped model tool contracts. Use bounded `read()` pages when a view is open,
and drop the watch receiver when the view disconnects.

[Documentation index](README.md) · [Project overview](../README.md)

## Test runner for RoomKit agents

Select `RunTests` with the same configured shell as the agent. The model calls `run_tests` with an executable in `program`, a list of literal arguments in `args`, and optionally `cwd` and `timeout_ms`. For example, `{"program":"npx","args":["vitest","run"]}` executes Vitest directly.

The result includes the process exit code, duration and a verdict of `passed`, `failed`, `timed_out` or `running`. A running result carries the process ID when the host moves a command to the background. The model receives the last 15 lines of each stream and any available archive IDs. The host can inspect both captured streams in structured content.
