//! Changes to the regular files immediately inside a host-selected directory.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::stream::{self, BoxStream, Stream, StreamExt};
use roomkit_tools_core::ToolError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::worker::{blocking, check};

/// How a regular file changed between two samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FolderEventKind {
    /// A name appeared after the initial sample.
    FileCreated,
    /// A file changed or was replaced under its previous name.
    FileModified,
}

/// One observed change. No file content or absolute path is read into the event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FolderEvent {
    /// Kind of change.
    pub kind: FolderEventKind,
    /// A single UTF-8 file name relative to the selected directory.
    pub name: String,
    /// File size at the sample that produced this event.
    pub size_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    bytes: u64,
    #[cfg(unix)]
    modified_ns: i128,
    #[cfg(unix)]
    inode: u64,
    #[cfg(windows)]
    modified: u64,
    #[cfg(windows)]
    created: u64,
}

type Snapshot = BTreeMap<String, Stamp>;

fn io(source: std::io::Error) -> ToolError {
    ToolError::Io {
        operation: "sample the watched directory",
        source,
    }
}

// Keep both the snapshot and the largest possible batch bounded, including
// on a directory full of entries that the caller would never receive.
const MAX_ENTRIES: usize = 16_384;

fn check_entry(index: usize, cancel: &CancellationToken) -> Result<(), ToolError> {
    check(cancel)?;
    if index >= MAX_ENTRIES {
        return Err(ToolError::LimitExceeded(
            "watched directory exceeds 16384 entries".into(),
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn open_directory(path: &Path) -> Result<File, ToolError> {
    use rustix::fs::{Mode, OFlags, open};
    open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|e| io(e.into()))
}

#[cfg(not(unix))]
fn open_directory(path: &Path) -> Result<File, ToolError> {
    let mut options = File::options();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0200_0000); // FILE_FLAG_BACKUP_SEMANTICS opens a directory.
    }
    options.read(true).open(path).map_err(io)
}

#[cfg(unix)]
fn scan(dir: &File, cancel: &CancellationToken) -> Result<Snapshot, ToolError> {
    use rustix::fs::{AtFlags, Dir, FileType, statat};
    let mut files = Snapshot::new();
    let entries = Dir::read_from(dir).map_err(|e| io(e.into()))?;
    for (index, entry) in entries.enumerate() {
        check_entry(index, cancel)?;
        let entry = entry.map_err(|e| io(e.into()))?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if matches!(name, "." | "..") {
            continue;
        }
        let stat = match statat(dir, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(s) if FileType::from_raw_mode(s.st_mode) == FileType::RegularFile => s,
            Ok(_) | Err(rustix::io::Errno::NOENT) => continue,
            Err(e) => return Err(io(e.into())),
        };
        files.insert(
            name.into(),
            Stamp {
                bytes: stat
                    .st_size
                    .try_into()
                    .map_err(|_| io(std::io::Error::other("invalid file size")))?,
                modified_ns: i128::from(stat.st_mtime) * 1_000_000_000
                    + i128::from(stat.st_mtime_nsec),
                inode: stat.st_ino,
            },
        );
    }
    Ok(files)
}

#[cfg(windows)]
fn scan(dir: &File, cancel: &CancellationToken) -> Result<Snapshot, ToolError> {
    use fs_at::os::windows::OpenOptionsExt;
    use std::io::ErrorKind;
    use std::os::windows::fs::MetadataExt;
    // The right to read size and times, which fs_at does not ask for by itself.
    // It is no right on the content, so a file another program holds without
    // sharing, such as a download in progress, still opens.
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    let mut files = Snapshot::new();
    let mut listing = dir.try_clone().map_err(io)?;
    let mut options = fs_at::OpenOptions::default();
    options.follow(false).desired_access(FILE_READ_ATTRIBUTES);
    for (index, entry) in fs_at::read_dir(&mut listing).map_err(io)?.enumerate() {
        check_entry(index, cancel)?;
        let entry = entry.map_err(io)?;
        let Some(name) = entry.name().to_str() else {
            continue;
        };
        if matches!(name, "." | "..") {
            continue;
        }
        let meta = match options.open_path_at(dir, name).and_then(|f| f.metadata()) {
            Ok(m) if m.is_file() && m.file_attributes() & 0x400 == 0 => m,
            Ok(_) => continue,
            // Windows refuses to open a deleted file while another program
            // still reads it, and lists its name until that program closes it.
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied) => {
                continue;
            }
            Err(e) => return Err(io(e)),
        };
        files.insert(
            name.into(),
            Stamp {
                bytes: meta.len(),
                modified: meta.last_write_time(),
                created: meta.creation_time(),
            },
        );
    }
    Ok(files)
}

#[cfg(not(any(unix, windows)))]
fn scan(_: &File, _: &CancellationToken) -> Result<Snapshot, ToolError> {
    Err(ToolError::UnsupportedResource(
        "folder events require Unix or Windows".into(),
    ))
}

async fn snapshot(directory: Arc<File>) -> Result<Snapshot, ToolError> {
    let cancel = CancellationToken::new();
    let _on_drop = cancel.clone().drop_guard();
    blocking("scan a watched directory", move || {
        scan(&directory, &cancel)
    })
    .await
}

struct Changes {
    previous: Snapshot,
    settling: BTreeMap<String, FolderEventKind>,
    wait_for_stable: bool,
}

impl Changes {
    fn update(&mut self, files: Snapshot) -> VecDeque<FolderEvent> {
        let mut due = VecDeque::new();
        for (name, file) in &files {
            let changed = match self.previous.get(name) {
                None => Some(FolderEventKind::FileCreated),
                Some(old) if old != file => Some(FolderEventKind::FileModified),
                Some(_) => None,
            };
            let kind = match (self.wait_for_stable, changed) {
                (false, change) => change,
                (true, Some(change)) => {
                    self.settling.entry(name.clone()).or_insert(change);
                    None
                }
                (true, None) => self.settling.remove(name),
            };
            if let Some(kind) = kind {
                due.push_back(FolderEvent {
                    kind,
                    name: name.clone(),
                    size_bytes: file.bytes,
                });
            }
        }
        self.settling.retain(|name, _| files.contains_key(name));
        self.previous = files;
        due
    }
}

/// A pull-driven stream of changes in one open directory. Dropping or closing
/// it stops sampling. Existing files establish the baseline.
pub struct FolderEventSource {
    events: Option<BoxStream<'static, Result<FolderEvent, ToolError>>>,
}

impl fmt::Debug for FolderEventSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FolderEventSource").finish_non_exhaustive()
    }
}

impl FolderEventSource {
    /// Open the directory and establish its baseline. By default poll every
    /// second. With `wait_for_stable`, a changed file has to survive another
    /// sample with the same metadata. This is a heuristic for quiet writes.
    ///
    /// # Errors
    /// Fails for an unreadable directory, over 16384 entries, or a poll
    /// interval outside 50 milliseconds to one minute.
    pub async fn new(
        folder: PathBuf,
        wait_for_stable: Option<bool>,
        poll_interval_ms: Option<u64>,
    ) -> Result<Self, ToolError> {
        let interval = poll_interval_ms.unwrap_or(1000);
        if !(50..=60_000).contains(&interval) {
            return Err(ToolError::InvalidInput(
                "poll_interval_ms must be between 50 and 60000".into(),
            ));
        }
        let directory = Arc::new(
            blocking("open the watched directory", move || {
                open_directory(&folder)
            })
            .await?,
        );
        let changes = Changes {
            previous: snapshot(Arc::clone(&directory)).await?,
            settling: BTreeMap::new(),
            wait_for_stable: wait_for_stable.unwrap_or(false),
        };
        let events = stream::try_unfold(
            (directory, changes, VecDeque::new()),
            move |(directory, mut changes, mut due)| async move {
                loop {
                    if let Some(event) = due.pop_front() {
                        return Ok(Some((event, (directory, changes, due))));
                    }
                    tokio::time::sleep(Duration::from_millis(interval)).await;
                    due = changes.update(snapshot(Arc::clone(&directory)).await?);
                }
            },
        );
        Ok(Self {
            events: Some(events.boxed()),
        })
    }

    /// End the stream and release the directory.
    pub fn close(&mut self) {
        self.events = None;
    }
}

impl Stream for FolderEventSource {
    type Item = Result<FolderEvent, ToolError>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.events
            .as_mut()
            .map_or(Poll::Ready(None), |s| s.as_mut().poll_next(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    #[tokio::test]
    async fn a_growing_file_keeps_its_initial_kind_until_stable() {
        let root = tempfile::tempdir().unwrap();
        let dir = Arc::new(open_directory(root.path()).unwrap());
        let file = root.path().join("item");
        let mut changes = Changes {
            previous: snapshot(Arc::clone(&dir)).await.unwrap(),
            settling: BTreeMap::new(),
            wait_for_stable: true,
        };
        for content in ["first", "second", "third revision"] {
            std::fs::write(&file, content).unwrap();
            assert!(
                changes
                    .update(snapshot(Arc::clone(&dir)).await.unwrap())
                    .is_empty()
            );
        }
        let event = changes
            .update(snapshot(Arc::clone(&dir)).await.unwrap())
            .pop_front()
            .unwrap();
        assert_eq!(event.kind, FolderEventKind::FileCreated);
        assert_eq!(event.size_bytes, 14);
        assert!(changes.update(snapshot(dir).await.unwrap()).is_empty());
    }

    #[tokio::test]
    async fn a_closed_source_yields_no_more_events() {
        let root = tempfile::tempdir().unwrap();
        let mut source = FolderEventSource::new(root.path().into(), None, None)
            .await
            .unwrap();
        source.close();
        assert!(source.next().await.is_none());
    }

    #[tokio::test]
    async fn a_folder_of_many_entries_lists_each_file_once_and_no_subfolder() {
        let root = tempfile::tempdir().unwrap();
        for index in 0..200 {
            let name = format!("rapport d'activité numéro {index:03}.txt");
            std::fs::write(root.path().join(name), "x").unwrap();
        }
        std::fs::create_dir(root.path().join("folder")).unwrap();
        let dir = Arc::new(open_directory(root.path()).unwrap());
        for _ in 0..2 {
            let files = snapshot(Arc::clone(&dir)).await.unwrap();
            assert_eq!(files.len(), 200);
            assert!(files.contains_key("rapport d'activité numéro 199.txt"));
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_file_another_program_holds_alone_is_observed() {
        use std::io::Write;
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = Arc::new(open_directory(root.path()).unwrap());
        let mut held = File::options()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(root.path().join("download"))
            .unwrap();
        held.write_all(b"half").unwrap();
        held.sync_all().unwrap();
        assert!(File::open(root.path().join("download")).is_err());
        let files = snapshot(dir).await.unwrap();
        assert_eq!(files["download"].bytes, 4);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_file_being_deleted_does_not_end_the_observation() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = Arc::new(open_directory(root.path()).unwrap());
        std::fs::write(root.path().join("kept"), "x").unwrap();
        let path = root.path().join("leaving");
        std::fs::write(&path, "x").unwrap();
        let reader = File::open(&path).unwrap();
        // Closed, it marks the file for deletion, which waits for the reader.
        drop(
            File::options()
                .access_mode(0x0001_0000) // DELETE
                .custom_flags(0x0400_0000) // FILE_FLAG_DELETE_ON_CLOSE
                .open(&path)
                .unwrap(),
        );
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 2);
        assert!(File::open(&path).is_err());
        let files = snapshot(dir).await.unwrap();
        assert_eq!(files.keys().collect::<Vec<_>>(), ["kept"]);
        drop(reader);
    }
}
