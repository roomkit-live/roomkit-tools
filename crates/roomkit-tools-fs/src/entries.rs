//! What `move`, `copy`, `make_directory` and `trash` share: the existing
//! entry a call names, the new path it names, renames that never replace,
//! and bounded copies staged beside their destination.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{MAIN_SEPARATOR, Path, PathBuf};

use roomkit_tools_core::ToolError;
use tokio_util::sync::CancellationToken;

use crate::PathKind;
use crate::mutation::{self, check_cancel, io};
use crate::paths::Root;

const RESOLVE: &str = "resolve the path";
const RESOLVE_PARENT: &str = "resolve the parent directory";
const INSPECT: &str = "inspect the path";
/// Bytes read and written between two cancellation checks of a copy.
const CHUNK: usize = 1024 * 1024;

/// An existing file or directory a call names; its last component is not
/// followed, so a symbolic link there is never taken for its target.
#[derive(Debug)]
pub(crate) struct Entry {
    /// The resolved parent joined with the entry's own name.
    pub(crate) path: PathBuf,
    /// Workspace-relative path, as results report it.
    pub(crate) relative: String,
    /// A file or a directory: other kinds are refused.
    pub(crate) kind: PathKind,
}

/// `input` without trailing separators, so that `photos/` names `photos`;
/// a lone separator is kept.
pub(crate) fn trimmed(input: &str) -> &str {
    let trimmed = input.trim_end_matches(['/', MAIN_SEPARATOR]);
    if trimmed.is_empty() { input } else { trimmed }
}

/// The existing file or directory `input` names, which a call is about to
/// change: `done` says what the call does to it, in its refusals ("moved").
///
/// Refuses a root of the workspace, however spelled, a symbolic link, an
/// entry that is neither a file nor a directory, and a directory holding a
/// root or an excluded directory, which would carry it along.
pub(crate) fn existing(root: &Root, input: &str, done: &str) -> Result<Entry, ToolError> {
    let input = trimmed(input);
    let joined = root.join(input)?;
    let refuse_root = || ToolError::AccessRefused(format!("a workspace root cannot be {done}"));
    if root
        .canonical(&joined, RESOLVE)
        .is_ok_and(|resolved| root.is_root(&resolved))
    {
        return Err(refuse_root());
    }
    if !mutation::ends_with_name(input) {
        return Err(ToolError::InvalidInput(
            "path must name a file or directory, not end with . or ..".into(),
        ));
    }
    let (Some(name), Some(parent)) = (joined.file_name(), joined.parent()) else {
        return Err(ToolError::InvalidInput(
            "path must name a file or directory".into(),
        ));
    };
    // A missing parent is named as the call wrote the entry, as `read` does.
    let parent = root.canonical(parent, RESOLVE_PARENT).map_err(|error| {
        if matches!(error, ToolError::InvalidInput(_)) {
            root.missing(&joined)
        } else {
            error
        }
    })?;
    let path = parent.join(name);
    let relative = root.relative(&path)?;
    let info = match fs::symlink_metadata(&path) {
        Ok(info) => info,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(root.missing(&joined));
        }
        Err(error) => return Err(io(INSPECT, error)),
    };
    let kind = if info.file_type().is_symlink() {
        return Err(ToolError::AccessRefused(format!(
            "{relative:?} is a symbolic link, which cannot be {done}; name what it points to"
        )));
    } else if info.is_dir() {
        PathKind::Directory
    } else if info.is_file() {
        PathKind::File
    } else {
        return Err(ToolError::UnsupportedResource(format!(
            "only files and directories can be {done}"
        )));
    };
    if root.is_root(&path) {
        return Err(refuse_root());
    }
    if root.holds_boundary(&path) {
        return Err(ToolError::AccessRefused(format!(
            "{relative:?} holds a workspace root or a private directory and cannot be {done}"
        )));
    }
    Ok(Entry {
        path,
        relative,
        kind,
    })
}

/// A path a call is about to create, beside or below existing directories.
#[derive(Debug)]
pub(crate) struct NewPath {
    /// The resolved existing parent joined with the new name, or the
    /// deepest existing ancestor joined with the missing names.
    pub(crate) path: PathBuf,
    /// Workspace-relative path, as results report it.
    pub(crate) relative: String,
    /// Missing parent directories to create, outermost first.
    pub(crate) parents: Vec<PathBuf>,
}

/// The new full path `input` names for an entry that `move` or `copy`
/// puts there. Nothing is created yet; whether something is there already
/// is the caller's to check, with [`occupied`].
pub(crate) fn new_path(root: &Root, input: &str) -> Result<NewPath, ToolError> {
    if input.ends_with(['/', MAIN_SEPARATOR]) || !mutation::ends_with_name(input) {
        return Err(ToolError::InvalidInput(
            "destination must be the new full path, ending with the entry's name".into(),
        ));
    }
    let (path, parents) = mutation::write_destination(root, input)?;
    let relative = root.relative(&path)?;
    Ok(NewPath {
        path,
        relative,
        parents,
    })
}

/// Whether anything is at `path`, a dangling symbolic link included.
pub(crate) fn occupied(path: &Path) -> Result<bool, ToolError> {
    mutation::exists(path).map_err(|error| io("inspect the destination", error))
}

/// The refusal of a destination something already occupies.
pub(crate) fn refuse_occupied(relative: &str) -> ToolError {
    ToolError::AccessRefused(format!(
        "destination {relative:?} already exists; nothing is overwritten"
    ))
}

/// Refuse a destination inside the directory it would be made from.
pub(crate) fn refuse_inside(
    entry: &Entry,
    destination: &Path,
    done: &str,
) -> Result<(), ToolError> {
    if entry.kind == PathKind::Directory && destination.starts_with(&entry.path) {
        return Err(ToolError::InvalidInput(format!(
            "a directory cannot be {done} into itself"
        )));
    }
    Ok(())
}

/// Rename `from` to `to` without replacing what is at `to`: an exclusive
/// rename where the system and the filesystem offer one (Linux, Apple
/// systems), else a check just before the rename, which only the workspace
/// lock covers. Something at `to` fails with [`io::ErrorKind::AlreadyExists`].
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        use rustix::io::Errno;
        match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(()),
            // No exclusive rename on this kernel or filesystem.
            Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => {}
            Err(error) => return Err(error.into()),
        }
    }
    if mutation::exists(to)? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

/// Whether `from` and `to` are one entry whose name differs in case only,
/// as on a case-insensitive filesystem, where renaming it changes the case.
#[cfg(unix)]
pub(crate) fn same_entry_in_another_case(from: &Path, to: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let same_name = match (from.file_name(), to.file_name()) {
        (Some(a), Some(b)) => match (a.to_str(), b.to_str()) {
            (Some(a), Some(b)) => a != b && a.to_lowercase() == b.to_lowercase(),
            _ => false,
        },
        _ => false,
    };
    same_name
        && from.parent() == to.parent()
        && match (fs::symlink_metadata(from), fs::symlink_metadata(to)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
}

/// Elsewhere the case of a name is changed by no rename of these tools.
#[cfg(not(unix))]
pub(crate) fn same_entry_in_another_case(_from: &Path, _to: &Path) -> bool {
    false
}

/// The host's bounds of a copy.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bounds {
    /// Files and directories, the copied directory included.
    pub(crate) entries: usize,
    /// Bytes of all files together.
    pub(crate) bytes: u64,
}

impl Bounds {
    /// Bounds from a limits type's fields, both positive and representable.
    pub(crate) fn new(entries: usize, bytes: usize) -> Result<Self, ToolError> {
        let bytes = u64::try_from(bytes).ok().filter(|bytes| *bytes != u64::MAX);
        match bytes {
            Some(bytes) if entries > 0 && bytes > 0 => Ok(Self { entries, bytes }),
            _ => Err(ToolError::InvalidInput(
                "max_entries and max_total_bytes must be positive and representable".into(),
            )),
        }
    }
}

/// What a copy holds, counted as it is surveyed or copied.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Tally {
    /// Files.
    pub(crate) files: usize,
    /// Directories, the copied directory included.
    pub(crate) directories: usize,
    /// Bytes of the files.
    pub(crate) bytes: u64,
}

impl Tally {
    fn count(&mut self, directory: bool, bounds: Bounds) -> Result<(), ToolError> {
        if self.files + self.directories >= bounds.entries {
            return Err(ToolError::LimitExceeded(format!(
                "the copy holds more than max_entries ({}) files and directories",
                bounds.entries
            )));
        }
        if directory {
            self.directories += 1;
        } else {
            self.files += 1;
        }
        Ok(())
    }

    fn add_bytes(&mut self, bytes: u64, bounds: Bounds) -> Result<(), ToolError> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > bounds.bytes {
            return Err(ToolError::LimitExceeded(format!(
                "the copy holds more than max_total_bytes ({}) bytes",
                bounds.bytes
            )));
        }
        Ok(())
    }
}

/// One entry of a walk below the entry being copied.
struct Visit<'a> {
    /// Where it is.
    path: &'a Path,
    /// Its path below the copied entry; empty for the entry itself.
    below: &'a Path,
    /// Its own metadata, its symbolic link not followed.
    info: &'a Metadata,
}

/// Visit `top` then everything below it, each directory before its
/// entries, never following a symbolic link, until `visit` fails.
fn walk(
    top: &Path,
    cancel: &CancellationToken,
    mut visit: impl FnMut(&Visit<'_>) -> Result<(), ToolError>,
) -> Result<(), ToolError> {
    let info = fs::symlink_metadata(top).map_err(|error| io(INSPECT, error))?;
    visit(&Visit {
        path: top,
        below: Path::new(""),
        info: &info,
    })?;
    if !info.is_dir() {
        return Ok(());
    }
    let mut pending = vec![PathBuf::new()];
    while let Some(below) = pending.pop() {
        let directory = top.join(&below);
        let entries =
            fs::read_dir(&directory).map_err(|error| io("read a directory to copy", error))?;
        for entry in entries {
            check_cancel(cancel)?;
            let entry = entry.map_err(|error| io("read a directory to copy", error))?;
            let info = entry
                .metadata()
                .map_err(|error| io("inspect an entry to copy", error))?;
            let path = entry.path();
            let below = below.join(entry.file_name());
            visit(&Visit {
                path: &path,
                below: &below,
                info: &info,
            })?;
            if info.is_dir() {
                pending.push(below);
            }
        }
    }
    Ok(())
}

/// Refuse what a copy does not take: a symbolic link, which it would have
/// to follow or recreate, or an entry that is neither a file nor a directory.
fn copyable(root: &Root, visit: &Visit<'_>) -> Result<bool, ToolError> {
    let kind = visit.info.file_type();
    let name = || {
        root.relative(visit.path)
            .unwrap_or_else(|_| "an entry".into())
    };
    if kind.is_symlink() {
        return Err(ToolError::UnsupportedResource(format!(
            "{:?} is a symbolic link: a copy does not follow or recreate links",
            name()
        )));
    }
    if !kind.is_dir() && !kind.is_file() {
        return Err(ToolError::UnsupportedResource(format!(
            "{:?} is neither a file nor a directory",
            name()
        )));
    }
    Ok(kind.is_dir())
}

/// Count what copying `entry` takes, refusing a symbolic link or a special
/// entry anywhere below it, before anything is written. Reads only.
pub(crate) fn survey(
    root: &Root,
    entry: &Entry,
    bounds: Bounds,
    cancel: &CancellationToken,
) -> Result<Tally, ToolError> {
    let mut tally = Tally::default();
    walk(&entry.path, cancel, |visit| {
        let directory = copyable(root, visit)?;
        tally.count(directory, bounds)?;
        if !directory {
            tally.add_bytes(visit.info.len(), bounds)?;
        }
        Ok(())
    })?;
    Ok(tally)
}

/// A complete copy, staged beside its destination under a hidden name,
/// that is not there yet: dropping it removes it.
#[derive(Debug)]
pub(crate) enum Staged {
    /// A copied file.
    File(tempfile::NamedTempFile),
    /// A copied directory and what it holds.
    Directory(tempfile::TempDir),
}

/// A staged copy, what it holds and the source entries it was copied from,
/// each directory before its entries.
#[derive(Debug)]
pub(crate) struct Copied {
    pub(crate) staged: Staged,
    pub(crate) tally: Tally,
    pub(crate) sources: Vec<(PathBuf, bool)>,
}

/// Copy `entry` into a hidden entry of `parent`, the destination's
/// directory, within `bounds`. Each file keeps its permission bits and its
/// modification time where the filesystem allows, and is synced; a
/// directory gets the mode of a new one. A failure or a cancellation leaves
/// nothing behind.
pub(crate) fn stage_copy(
    root: &Root,
    entry: &Entry,
    parent: &Path,
    bounds: Bounds,
    cancel: &CancellationToken,
) -> Result<Copied, ToolError> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".roomkit-copy-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The umask applies, as to any new file or directory.
        builder.permissions(fs::Permissions::from_mode(match entry.kind {
            PathKind::Directory => 0o777,
            PathKind::File | PathKind::Symlink | PathKind::Other => 0o666,
        }));
    }
    let mut tally = Tally::default();
    let mut sources = Vec::new();
    let staged = match entry.kind {
        PathKind::Directory => {
            let staged = builder
                .tempdir_in(parent)
                .map_err(|error| io("stage the copy", error))?;
            walk(&entry.path, cancel, |visit| {
                let directory = copyable(root, visit)?;
                tally.count(directory, bounds)?;
                let target = staged.path().join(visit.below);
                if directory {
                    if !visit.below.as_os_str().is_empty() {
                        fs::create_dir(&target)
                            .map_err(|error| io("create a copied directory", error))?;
                    }
                } else {
                    let mut file = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&target)
                        .map_err(|error| io("create a copied file", error))?;
                    copy_file(visit, &mut file, &mut tally, bounds, cancel)?;
                }
                sources.push((visit.path.to_path_buf(), directory));
                Ok(())
            })?;
            Staged::Directory(staged)
        }
        PathKind::File | PathKind::Symlink | PathKind::Other => {
            let mut staged = builder
                .tempfile_in(parent)
                .map_err(|error| io("stage the copy", error))?;
            walk(&entry.path, cancel, |visit| {
                if copyable(root, visit)? {
                    return Err(ToolError::AccessRefused(
                        "the file changed into a directory; list it again".into(),
                    ));
                }
                tally.count(false, bounds)?;
                copy_file(visit, staged.as_file_mut(), &mut tally, bounds, cancel)?;
                sources.push((visit.path.to_path_buf(), false));
                Ok(())
            })?;
            Staged::File(staged)
        }
    };
    check_cancel(cancel)?;
    Ok(Copied {
        staged,
        tally,
        sources,
    })
}

/// Copy the file `visit` names into `target`, checking cancellation and
/// the byte bound between chunks, then give it the source's permission bits
/// and modification time, and sync it.
fn copy_file(
    visit: &Visit<'_>,
    target: &mut File,
    tally: &mut Tally,
    bounds: Bounds,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    let mut source = File::open(visit.path).map_err(|error| io("open a file to copy", error))?;
    let mut buffer = vec![0; CHUNK];
    loop {
        check_cancel(cancel)?;
        let read = match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(io("read a file to copy", error)),
        };
        tally.add_bytes(read as u64, bounds)?;
        let chunk = buffer.get(..read).unwrap_or_default();
        target
            .write_all(chunk)
            .map_err(|error| io("write a copied file", error))?;
    }
    target
        .set_permissions(visit.info.permissions())
        .map_err(|error| io("preserve file permissions", error))?;
    if let Ok(modified) = visit.info.modified() {
        // A filesystem without modification times keeps the copy's own.
        target.set_modified(modified).ok();
    }
    target
        .sync_all()
        .map_err(|error| io("sync a copied file", error))
}

/// Put a staged copy at `target`, which must still be free; the commit
/// point of a copy.
pub(crate) fn commit_copy(staged: Staged, target: &Path, relative: &str) -> Result<(), ToolError> {
    let refused = |error: io::Error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            refuse_occupied(relative)
        } else {
            io("put the copy in place", error)
        }
    };
    match staged {
        Staged::File(file) => file
            .persist_noclobber(target)
            .map(drop)
            .map_err(|error| refused(error.error)),
        Staged::Directory(directory) => {
            rename_new(directory.path(), target).map_err(refused)?;
            // In place: no longer the staged copy to remove.
            drop(directory.keep());
            Ok(())
        }
    }
}

/// Remove the source entries of a copy now in place, entries before their
/// directory. A directory that gained an entry since is left, and fails.
pub(crate) fn remove_sources(sources: &[(PathBuf, bool)]) -> Result<(), ToolError> {
    for (path, directory) in sources.iter().rev() {
        if *directory {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        }
        .map_err(|error| {
            io(
                "remove the source, already copied to the destination",
                error,
            )
        })?;
    }
    Ok(())
}
