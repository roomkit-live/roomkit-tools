# Filesystem tools

All paths are resolved beneath a host-selected workspace. A path that lexically
leaves it at any point (an absolute path elsewhere, or a `..` above the root,
even when later components come back inside) is refused before the filesystem
is consulted, so the error is the same whether or not the target exists.
Accepted paths are then canonicalized, and a path beneath a symlink that leads
outside the root is refused whether or not it exists there. A workspace symlink
whose own target is missing still answers differently from one whose target
exists; that target is fixed by whoever created the link, not chosen by the
model, and the tools cannot create links. A path inside the workspace that
names nothing is invalid input naming it as written below the root, such as
`no such file or directory: src/absent.rs`; other I/O failures keep their
fixed words. Every path in a result is workspace-relative, with `/` separators
and `.` for the root; the host's absolute paths are not returned.
These checks assume a host-controlled filesystem; they do not provide an OS
sandbox against concurrent path replacement. Select RoomKit classes such as `Read` and `Edit`, or use their
standalone `ReadTool` and `EditTool` counterparts. Examples below assume an async
function and an existing `./workspace` directory.

## Shared mutation scope

`Workspace` is an explicit shared root and mutation scope. Building `WriteTool`,
`EditTool`, `PatchTool`, `MoveTool`, `CopyTool`, `MakeDirectoryTool` and
`TrashTool`, and their RoomKit `Write`, `Edit`, `Patch`, `Move`, `Copy`,
`MakeDirectory` and `Trash`, from the same object serializes their
read/prepare/commit operations,
including concurrent first calls and reuse across event loops. Read-only tools
accept it as a path and do not acquire that lock. A plain path also works, but
each mutation tool then owns an independent scope; equal path strings do not
share a global lock. External editors and separately created workspaces are not
coordinated by this object.

`workspace.scoped(roots, excluded)` gives the same workspace with another path
scope. Each entry of `roots` is an absolute directory the tools may also use, as
a pair: its canonical path and the spelling callers may write. The directories in
`excluded` are refused, unless one of `roots` grants a directory inside them.
`ReadTool`, `ListTool`, `GlobTool`, `GrepTool`, `DiffTool`, `CodeOutlineTool`,
`ViewImageTool`, `OcrTool` and `PdfReadTool` take the scope of the workspace they
are created from, as the mutation tools do; they also have a `scoped` method of
their own. Process tools only take the workspace's path: the scope does not bind
what a command reads or writes.

## Reading text

`ReadTool` returns complete lines, one-based numbers and a continuation
offset. Defaults are 2,000 lines, 50 KiB of rendered output and 8 MiB of
file input. It rejects non-text files, files above the ingestion bound,
and an individual line that cannot fit in a page. It scans in 64 KiB chunks,
retaining only the page and a bounded current line. Raise
`ReadLimits::max_file_bytes` explicitly for larger files; the default remains
8 MiB. The entire file is still scanned to validate UTF-8/NUL and compute a
`revision`, including when only a small page was requested. Cancellation can
interrupt the scan between chunks. The host owns the root and limits.

```python
from roomkit_tools import ReadTool

read = await ReadTool.create("./workspace")
page = await read.read("notes.txt", offset=1, limit=20)
print(page["text"])
print(page["data"]["revision"], page["data"]["next_offset"])
```

Reconstruct source from `data.lines` when needed; `text` adds line numbers for
presentation. A page may not contain the whole file. The `revision` hashes all
raw source bytes, including BOM and line endings.

## Directory listing, globbing and text search

The standalone discovery tools use the same construction and result shape:

```python
from roomkit_tools import GlobTool, GrepTool, ListTool

# Inside an async function:
listing = await ListTool.create("./workspace", max_entries=100)
glob = await GlobTool.create("./workspace")
grep = await GrepTool.create("./workspace", max_context_lines=5)

directories = await listing.list()
paths = await glob.glob("**/*.txt")
matches = await grep.grep("blue", include="**/*.txt", context_before=2)
```

`list`, `glob` and `grep` accept a one-based `offset` and optional `limit`;
resume with `data.next_offset`. Grep offsets count matching lines, not context.
The searched `path`, discovered entries and matches are workspace-relative and
usable by `read`. Every page rescans; results are not snapshots across external edits.
Hidden entries are included. Glob and grep leave out what the workspace's
`.gitignore` and `.ignore` files exclude, from the root down to each
directory, and `.git`, without entering them; `include_ignored=True` scans
everything. In a Git repository they also apply its `.git/info/exclude`
(a worktree's is its repository's) and, when the workspace is a directory
below the repository's root, the ignore files of the directories between
them; Git's global excludes file is not read. A `.git` file is followed
only to a directory holding a regular `HEAD`, and a store that cannot be read
adds no rules rather than failing the call. A `path` searched explicitly is searched even when ignored. As in
ripgrep, the `.ignore` rules of every level decide before any `.gitignore`
rule, the deepest matching rule of each kind first. An ignore file over
256 KiB, or more than 2 MiB of them in one scan, fails the call as a limit,
and one the scan cannot read fails it, each naming the file; one above the
workspace is named with `..`, as `../.gitignore`.
Child symlinks are not traversed. Grep supports Rust regex syntax, `literal=True`,
`ignore_case=True`, `include`, `context_before` and `context_after`. Context
beyond `max_context_lines` is capped, as `diff` caps its own, and the facts
line states the context used, as `[context_before=20, context_after=20]`.
It skips binary and non-UTF-8 files, and files over `max_file_bytes`, and
reports them in `data.skipped_files`; the facts line names the first one, as
`first_skipped_file="scan.pdf"`. A file whose first 8 KiB hold a NUL or bytes
that are not UTF-8 is binary: the rest of it is not read, nor counted toward
`max_total_bytes`. All three
tools skip entries whose names are not UTF-8, without searching a skipped
directory, and report them in `data.skipped_entries`. A grep `include` without
`/` filters file names at any depth, as `rg -g` does: `*.rs` keeps every Rust
file below the searched `path`. With a `/`, it matches the path relative to
`path`, like a glob pattern. A glob pattern, or an `include` with `/`, without
`**` or a `[...]` class only scans as many directory levels as it has
components: glob's `*.rs` reads only the search directory, so unrelated large or
deep subtrees do not exhaust the scan bounds. The scan of such a pattern starts
at its leading directories without glob syntax: `src/**/*.rs` scans `src` only,
however large its siblings.

Glob matches paths, and grep reads and matches files, on a blocking worker,
never on the async executor. Cancellation, or dropping the call, returns at
once. Glob's worker checks cancellation before each entry. Lines longer than
`max_line_bytes` are not handed to grep's regex: they are not searched, can
still appear as context, and are counted in `data.skipped_lines`. Grep's worker
checks cancellation before each file and each line, so it stops after at most
one line of up to `max_line_bytes`. A match that does not fit
`max_output_bytes` together with its context ends the page before it; when it
is the first match of a page it is returned alone with `clipped: true`, its
context omitted and its `text` cut at a UTF-8 boundary to fit, so the next
offset always moves past it.

Host bounds are explicit constructor keywords for both APIs:

| Tool | Host bounds and defaults |
| --- | --- |
| `List` / `ListTool` | `max_entries=200`, `max_output_bytes=51200`, `max_scan_entries=10000` |
| `Glob` / `GlobTool` | `max_matches=200`, `max_output_bytes=51200`, `max_scan_entries=10000`, `max_depth=32` |
| `Grep` / `GrepTool` | Same glob bounds, plus `max_file_bytes=8388608`, `max_total_bytes=33554432`, `max_context_lines=20` per side, `max_line_bytes=65536` |

Omitted bounds retain Rust defaults. Bounds must be positive, except
`max_context_lines=0` disables context. `max_scan_entries`, `max_depth` and
grep's `max_total_bytes` never fail the call: reached mid-scan, the tool
returns what it found, sorted, with `truncated: true`, and
the facts line names the bound and the path where the scan stopped, as
`[truncated_by=max_scan_entries, stopped_at="data"]`; `next_offset` pages
through what was found. Narrow `path`, the pattern or `include` to see past
it:

- `max_scan_entries`: glob and grep visit directories in path order, the
  first ones whole, and stop in the directory where the bound is reached;
  `list` of a larger directory returns the entries read until then, in no
  particular selection. Ignored entries count toward the bound.
- `max_depth`: a directory below it is listed but not entered, and the first
  one is named.
- `max_total_bytes`: grep returns the matches found so far, with no
  `next_offset`, and names the file it stopped at. Every page reads from the
  first file, so a deep page or a rare pattern can meet it. When the scan
  bound stopped the walk too, the facts name the stop first in path order,
  where the search began to miss files.

A file over `max_file_bytes` is skipped and counted. Output pagination is
reported explicitly. Run the standalone
[discovery example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/files/discover_files.py) with
`.venv/bin/python ../roomkit-examples/python/tools/files/discover_files.py`; it needs no RoomKit or model.

## Creating and editing files

For standalone mutations, share one workspace and pass the latest revision:

```python
from roomkit_tools import EditTool, ReadTool, Workspace, WriteTool

# Inside an async function:
workspace = Workspace("./workspace")
read = await ReadTool.create(workspace)
write = await WriteTool.create(workspace)
edit = await EditTool.create(workspace)

created = await write.write("notes.txt", "Status: draft\n")
before = await read.read("notes.txt")
updated = await edit.edit(
    "notes.txt", "draft", "ready", expected_revision=before["data"]["revision"]
)
```

To review a proposed change before applying it, call `edit.preview(...)` or
`write.preview(...)` with the same arguments as the mutation. Each returns a
`MutationPreview` and leaves files and parent directories untouched.

```python
change = ("notes.txt", "ready", "approved")
review = await edit.preview(*change)
print(review.text)
# After approval of the same change, pass the reviewed revision back.
await edit.edit(*change, expected_revision=review.expected_revision)
```

`text` is a unified diff, empty for identical contents. When `clipped` is true,
the diff is incomplete or replaced by a notice. Review the full arguments
before approval. The original revision is available even for a clipped diff.
For a new file, `expected_revision` is `None`. Keep `overwrite=False` when
applying the write so a file created during review is protected.

`write(path, content, overwrite=False, expected_revision=None)` writes complete
UTF-8 content. Replacing an existing file requires `overwrite=True`, including
when a matching revision is supplied. `edit(path, old_text, new_text,
replace_all=False, expected_revision=None)` replaces an exact nonempty passage.
Multiple matches require `replace_all=True`; no matches are refused. Empty
`new_text` removes the passage and keeps the file. Both preserve raw line endings
and BOM, and refuse leaf symlinks and NUL/binary content. `write` automatically
creates missing parent directories (up to 64 levels) inside its root and returns
them in `created_directories`. Input/revision checks run before directory creation;
parents can remain if subsequent I/O or cancellation prevents the file commit.
`edit` requires an existing file; patch operations still require existing parents.

`read` shows each line without its line ending, so a CRLF file reads like an LF
one. When every line ending of the file being edited is CRLF, `edit` takes LF
endings in `old_text` and `new_text` as CRLF, and patch does the same for
`old_content` and `new_content`; text already written with CRLF is unchanged,
and the file stays CRLF throughout. A file with mixed or LF endings is matched
exactly. One case needs exact text: a line whose own text ends in a carriage
return (`a\r\r\n` in the file, which `read` shows as `a\r`). An LF after that
`\r` reads as a CRLF already written and is kept, so `a\r` followed by LF does
not match: the call fails and nothing is written. Write that line's ending as
`\r\r\n`.

Both constructors accept `max_file_bytes` (8 MiB by default), bounding source,
arguments and result as applicable. Results contain changed/created flags or
replacement counts, byte counts and the resulting content revision. The optional
`expected_revision` checks the destination inside the shared mutation lock before
writing; a stale revision is refused even when the selected text still matches.
It requires an existing destination, so omit it for creation. This is not an OS
compare-and-swap against external editors. Read before editing or overwriting,
then use the revision returned by read/write/edit.

Every mutation stages the complete new content in a temporary file beside the
destination, then renames it into place. A file created by `write` or a patch
`add` gets the mode of ordinary file creation (on Unix, 0o666 minus the process
umask, as with `std::fs::write` or Python's `open`). A replacement keeps the
destination's permission bits, and a move keeps its source's.

Replacing by rename gives the path a new file, so only those permission bits
carry over:

- owner and group become those of the process, and extended attributes and
  ACLs are not copied;
- a hard link to the old file is broken: other links keep the old content;
- the staged file is synced before the rename, but the parent directory is not,
  so a crash shortly after a commit can lose the rename itself.

Hosts that rely on ownership, extended attributes, ACLs or hard links should
not expose these tools on such files.

Cancellation requests stopping before commit. A commit that has already started
may finish even if Python receives `CancelledError` or RoomKit times out; the
Rust worker keeps the shared lock until completion. Read the file before retrying
an interrupted mutation. See the standalone [mutation example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/files/edit_file.py),
run with `.venv/bin/python ../roomkit-examples/python/tools/files/edit_file.py`, for a complete flow including
stale-revision refusal.

## Moving, copying, making directories and the trash

Four tools file what the person has, each selected on its own: `move`, `copy`,
`make_directory` and `trash`. None overwrites anything, and each description
tells the model to act only on what the person asked for or agreed to: a host
that wants a confirmation first asks it through RoomKit's policies or hooks.

```python
from roomkit_tools import MakeDirectoryTool, MoveTool, TrashTool, Workspace

# Inside an async function:
workspace = Workspace("./workspace")
move = await MoveTool.create(workspace)
make_directory = await MakeDirectoryTool.create(workspace)
trash = await TrashTool.create(workspace)

await make_directory.make_directory("Documents/pdf")  # created: True, then False
filed = await move.move("Downloads/report.pdf", "Documents/pdf/report.pdf")
# filed["data"]: source, destination, kind ("file"), created_directories
await trash.trash("Downloads/old-report.pdf")
```

`move(source, destination)` moves or renames a file or directory;
`copy(source, destination)` copies a file, or a directory with everything in it.
`destination` is the entry's new full path, ending with its name, never a
directory to put it in: `Documents/pdf/report.pdf`, not `Documents/pdf/`. A
destination that exists is refused, and missing parent directories are created
(up to 64 levels) and listed in `created_directories`. Both refuse a root of
the workspace, a directory holding a root or an excluded directory (it would
carry it along), a symbolic link as the source (name what it points to), and a
directory into itself or one of its descendants. On a filesystem that ignores
case, a move whose destination differs from the source only in case renames it.

By default `CopyTool` uses the same workspace for both paths. A host can
grant read access to another directory for copies into the project.

```python
from roomkit_tools import CopyTool, Workspace

project = Workspace("./workspace")
downloads = Workspace("./Downloads")
copy = await CopyTool.create(project, source_workspace=downloads)
await copy.copy("report.pdf", "Documents/report.pdf")
```

Here `source` resolves under `./Downloads`, and `destination` resolves under
`./workspace`. The project keeps its mutation lock and write permissions.
To read from both roots, pass a workspace extended with `scoped()` as
`source_workspace`. Only the host sets this option when building the tool.

Within one filesystem, a move is a rename, atomic. On Linux and Apple systems,
where the filesystem supports it, the rename itself refuses a destination
created meanwhile by another program; elsewhere the destination is checked
just before, under the workspace lock. Across
filesystems, it copies, as `copy` does, beside the destination, puts the copy in
place, and only then removes the source, entry by entry. Once the copy is in
place the source is removed even if the call is cancelled; if removing it fails,
the call fails with the copy complete at the destination and what remains of
the source left where it was. An entry added to the source meanwhile is never
removed.

A copy counts what a directory holds first: past `max_entries` (10,000 files
and directories, the copied directory included) or `max_total_bytes` (1 GiB of
file content), or with a symbolic link or a special file anywhere in it, it is
refused before anything is written. Links are neither followed nor recreated.
The copy is written under a hidden `.roomkit-copy-` name beside its
destination and put in place whole; one that fails or is cancelled is removed.
Each file keeps its permission bits and its modification time, and is synced;
directories get the mode of ordinary creation. As with the other mutations,
owner, group, extended attributes and ACLs are not copied. `MoveTool` takes the
same two bounds, which apply to a move across filesystems only.

`make_directory(path)` creates a directory and its missing parents. A
directory already there, or a symbolic link to one in the workspace, is no
error: `created` is false. A file or another link at the path is refused.

`trash(path)` puts a file or directory in the system's trash, from which the
person can restore it; it never deletes. It uses the macOS Trash (through the
file manager service, which asks no permission; Finder's Put Back may not be
offered for the entry), the freedesktop.org trash on Linux and other Unix
desktops, and the Recycle Bin on Windows. Where the system has no trash the
tool can use, or an entry cannot go to it, the call fails and nothing is
deleted. It refuses what `move` refuses as a source. Tests must not call it on
an entry it would accept: the entry would land in the developer's trash.

Results name paths as the other tools do: relative to the workspace, or
absolute within a root added by `scoped`. A cancellation before the commit
leaves everything as it was, apart from parent directories already created.

## Comparing and applying changes

Compare two existing files and preview or apply a batch:

```python
from roomkit_tools import DiffTool, PatchTool, Workspace

workspace = Workspace("./workspace")
diff = await DiffTool.create(workspace)
patch = await PatchTool.create(workspace)
comparison = await diff.diff("current.txt", "proposed.txt", context_lines=3)
print(comparison["text"])

changes = [
    {"op": "update", "path": "current.txt",
     "old_content": "count=2\n", "new_content": "count=3\n"},
    {"op": "add", "path": "summary.txt", "content": "Count increased.\n"},
]
preview = await patch.patch(changes)  # dry_run=True: no files are changed.
print(preview["text"])
result = await patch.patch(changes, dry_run=False)
print(result["data"]["completed"], result["data"]["applied"], result["data"]["failure"])
```

`DiffTool` returns complete structured hunks and unified-style text. It compares
exact UTF-8 bytes, including BOM and line endings, without consulting Git or
modifying files. Its two reads are not a transactional snapshot. Defaults:
8 MiB/file, 20,000 lines/file, 1,000,000 comparison steps, 50 KiB rendered output
and 100 context lines/side. The comparison is a Myers diff, which finds as few
removed and added lines as any alignment allows; `max_comparison_cells` bounds
its work once the common first and last lines are set aside: each remaining
line examined, then each step of the search; against an empty side there is
no search. That work grows with the number of changed lines, about twice their
count squared, not with the files' length: two changes at both ends of a
20,000-line file compare well within the default, while 707 lines put in
reverse order exceed it. Constructor keywords `max_file_bytes`, `max_lines`,
`max_comparison_cells`, `max_output_bytes` and `max_context_lines` set those
bounds; context may be zero. An oversized comparison fails `diff` instead of
clipping; a patch's preview is clipped instead (see below).

`PatchTool` accepts structured `changes`, not textual Git/Codex patches or the
text returned by `diff`. Operations are `add` (`path`, `content`), `update`
(`path`, `old_content`, `new_content`), `delete` (`path`, `old_content`) and
`move` (`from`, `to`, `old_content`, optional `new_content`). Omitted/null move
content preserves the source bytes. Existing sources must match the complete
`old_content` exactly, apart from the CRLF rule above; this is patch's
stale-content check, rather than an
`expected_revision` argument. A numbered or truncated `read` display cannot be
used verbatim as that content. Paths must be distinct, parents must exist and
add/move destinations must be absent.

All changes are prepared before writing. An omitted `dry_run` means preview;
explicit `False` applies a freshly validated batch. Previews do not reserve files.
Defaults are 32 operations, 16 MiB combined argument bytes, plus the diff bounds
above. Constructor keywords also include `max_changes` and `max_input_bytes`.
Preview context is three lines capped by `max_context_lines`. A preview never
refuses the patch for its size, whether it previews or applies:
`max_output_bytes` caps the combined diffs, and the preview that reaches it is
cut at a line and ends `[clipped=true, additions=N, deletions=M]`, later ones
keeping their heading and that line; past `max_comparison_cells`, a preview shows
the lines between the common first and last ones replaced whole, its counts
those of that region, and ends `[compared=whole]`. A preview's
`text` starts `preview only: nothing written; call again with dry_run: false`.
An applied patch's `text` lists its effects, any failure and the changes
after it that were never applied (`not applied #3 add "notice"`), not the
diffs;
`data.previews` still holds them.

Inspect `completed`, `applied` and `failure`: batches do not promise multi-file
rollback. A move records destination creation and source removal separately.
Cancellation may leave committed effects; reread affected files before retrying.
The shared Workspace serializes patch with write/edit, including preparation
and preview. See [the runnable comparison/patch example](https://github.com/roomkit-live/roomkit-examples/blob/main/python/tools/files/patch_files.py):
`.venv/bin/python ../roomkit-examples/python/tools/files/patch_files.py`.

[Documentation index](README.md) · [Project overview](../README.md)
