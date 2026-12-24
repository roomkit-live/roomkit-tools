//! Workspace paths shared by root-configured tools: the lexical check made
//! before any filesystem call, then canonical containment. No I/O happens
//! here; callers supply canonicalization.

use std::io;
use std::path::{Component, Path, PathBuf};

use crate::ToolError;

/// A host-selected workspace root and the path rules tools apply beneath it.
///
/// Tools canonicalize the root themselves, then use this value to refuse
/// model-supplied paths that lexically leave the workspace, at any point,
/// before any filesystem call can reveal whether they exist
/// ([`WorkspaceRoot::join`]); to refuse an accepted path that canonicalizes
/// outside the root ([`WorkspaceRoot::resolve`], with the caller's
/// canonicalization); and to present resolved paths relative to the root
/// ([`WorkspaceRoot::relative`]). It performs no I/O itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceRoot {
    canonical: PathBuf,
    alias: Option<PathBuf>,
    /// The canonical root as hosts and models write it, where that differs.
    plain: Option<PathBuf>,
    extra: Vec<Self>,
    excluded: Vec<PathBuf>,
}

impl WorkspaceRoot {
    /// Pair the canonical root with the absolute spelling the host supplied.
    ///
    /// When the host's spelling differs (for example through a symbolic link
    /// in a parent directory), absolute inputs written with it stay accepted
    /// by the lexical check; canonical containment still decides access.
    /// A spelling with a `..` component gives no alias: after a symbolic link,
    /// `..` need not lead where its lexical form says, so the lexical form
    /// could name an unrelated directory.
    pub fn new(canonical: PathBuf, given: &Path) -> Self {
        let parent = given.components().any(|c| c == Component::ParentDir);
        let given: PathBuf = given.components().collect();
        let alias = (given.is_absolute() && !parent && given != canonical).then_some(given);
        let plain = Some(plain_path(&canonical)).filter(|plain| *plain != canonical);
        Self {
            canonical,
            alias,
            plain,
            extra: Vec::new(),
            excluded: Vec::new(),
        }
    }

    /// A canonical `path` as people and programs write it: on Windows, without
    /// the `\\?\` it starts with, which many programs refuse.
    #[must_use]
    pub fn plain(path: &Path) -> PathBuf {
        plain_path(path)
    }

    /// Add host-authorized absolute roots to this scope. Each root excludes protected
    /// directories at or below it. An explicit extra root may grant a private subdirectory
    /// of an excluded tree without granting access to its siblings. On Windows, these
    /// canonical paths may come without their `\\?\` prefix.
    #[must_use]
    pub fn scoped(&self, roots: &[(PathBuf, PathBuf)], excluded: &[PathBuf]) -> Self {
        let excluded: Vec<_> = excluded.iter().map(|dir| verbatim(dir)).collect();
        Self {
            canonical: self.canonical.clone(),
            alias: self.alias.clone(),
            plain: self.plain.clone(),
            extra: roots
                .iter()
                .map(|(path, given)| {
                    let mut root = Self::new(verbatim(path), given);
                    let below = |dir: &&PathBuf| dir.starts_with(&root.canonical);
                    let below: Vec<_> = excluded.iter().filter(below).cloned().collect();
                    root.excluded = below;
                    root
                })
                .collect(),
            excluded,
        }
    }

    fn selected(&self, path: &Path) -> &Self {
        self.extra
            .iter()
            .filter(|root| root.below_root(path).is_ok())
            .max_by_key(|root| root.canonical.components().count())
            .unwrap_or(self)
    }

    /// The owning root for a joined path, e.g. for directory ignore rules.
    pub fn owning_root(&self, path: &Path) -> &Path {
        self.selected(path).path()
    }

    /// Whether `path`, a resolved path, is the root, one of the added roots
    /// or an excluded directory, or a directory holding one of them.
    ///
    /// Moving, copying or removing such a path would carry a root or a
    /// private directory along, out of the scope the host set.
    pub fn holds_boundary(&self, path: &Path) -> bool {
        std::iter::once(&self.canonical)
            .chain(self.extra.iter().map(|root| &root.canonical))
            .chain(&self.excluded)
            .any(|boundary| boundary.starts_with(path))
    }

    fn permitted(&self, path: &Path) -> Result<(), ToolError> {
        if self.excluded.iter().any(|dir| path.starts_with(dir)) {
            return Err(outside());
        }
        Ok(())
    }

    /// The canonical root directory.
    pub fn path(&self) -> &Path {
        &self.canonical
    }

    /// Join a model-supplied path to the root, refusing lexical escapes.
    ///
    /// An absolute path must start with the canonical root or the host's
    /// spelling of it, and that prefix is removed. The rest, like a relative
    /// path, is walked component by component without consulting the
    /// filesystem: a `..` that would go above the root is refused, even when
    /// later components come back inside. The returned path is the canonical
    /// root joined with that rest, unnormalized, so a caller's
    /// canonicalization keeps the filesystem's meaning of `..` after a
    /// symbolic link and never looks up a directory the input names outside
    /// the root.
    ///
    /// # Errors
    /// Returns invalid input for an empty path, and an access refusal for an
    /// absolute path that does not start with the root, or a path whose `..`
    /// components go above the root at any point.
    pub fn join(&self, input: &str) -> Result<PathBuf, ToolError> {
        self.join_inner(input)
            .map_err(|error| self.describe(error, Path::new(input)))
    }

    fn describe(&self, error: ToolError, path: &Path) -> ToolError {
        if (!self.extra.is_empty() || !self.excluded.is_empty())
            && let ToolError::AccessRefused(reason) = &error
        {
            return ToolError::AccessRefused(format!("{reason}: {}", plain_path(path).display()));
        }
        error
    }

    fn join_inner(&self, input: &str) -> Result<PathBuf, ToolError> {
        if input.is_empty() {
            return Err(ToolError::InvalidInput("path must not be empty".into()));
        }
        let input = Path::new(input);
        let root = self.selected(input);
        let below = if input.is_absolute() {
            root.below_root(input)?
        } else {
            input
        };
        stays_below(below)?;
        let joined = root.canonical.join(below);
        root.permitted(&joined)?;
        Ok(joined)
    }

    /// The part of an absolute path below the canonical root, however written.
    fn below_root<'a>(&self, input: &'a Path) -> Result<&'a Path, ToolError> {
        std::iter::once(&self.canonical)
            .chain(&self.alias)
            .chain(&self.plain)
            .find_map(|root| input.strip_prefix(root).ok())
            .ok_or_else(outside)
    }

    /// Canonicalize a path that [`WorkspaceRoot::join`] returned, or one of
    /// its parents, with `canonicalize`, and refuse a result outside the root.
    ///
    /// When the path cannot be canonicalized, for example because it does
    /// not exist, its deepest ancestor that can be decides: outside the root,
    /// the path is refused, so the error does not reveal whether something
    /// exists beyond a symbolic link that leaves the workspace; inside, the
    /// failure is returned as I/O with `operation`, except a path that does
    /// not exist, which is [`WorkspaceRoot::missing`]. Tools pass
    /// [`std::fs::canonicalize`], whose calls block: async callers run this on
    /// a blocking worker.
    ///
    /// # Errors
    /// Returns an access refusal outside the root, invalid input for a path
    /// that does not exist, or I/O when the path cannot be canonicalized.
    pub fn resolve(
        &self,
        path: &Path,
        operation: &'static str,
        canonicalize: impl Fn(&Path) -> io::Result<PathBuf>,
    ) -> Result<PathBuf, ToolError> {
        self.resolve_inner(path, operation, canonicalize)
            .map_err(|error| self.describe(error, path))
    }

    fn resolve_inner(
        &self,
        path: &Path,
        operation: &'static str,
        canonicalize: impl Fn(&Path) -> io::Result<PathBuf>,
    ) -> Result<PathBuf, ToolError> {
        let root = self.selected(path);
        root.below_root(path)?;
        root.permitted(path)?;
        match canonicalize(path) {
            Ok(resolved) => root.contain(resolved),
            Err(source) => {
                root.refuse_outside_ancestor(path, canonicalize)?;
                if source.kind() == io::ErrorKind::NotFound {
                    return Err(self.missing(path));
                }
                Err(ToolError::Io { operation, source })
            }
        }
    }

    /// The refusal of a path below the root that names nothing, for a
    /// path [`WorkspaceRoot::join`] returned: invalid input naming it as
    /// written below the root, so a model reads which path to correct.
    pub fn missing(&self, path: &Path) -> ToolError {
        let below = path.strip_prefix(&self.canonical).unwrap_or(path);
        let below = below.display().to_string();
        ToolError::InvalidInput(format!("no such file or directory: {}", slashed(&below)))
    }

    fn contain(&self, resolved: PathBuf) -> Result<PathBuf, ToolError> {
        self.permitted(&resolved)?;
        if resolved.starts_with(&self.canonical) {
            Ok(resolved)
        } else {
            Err(outside())
        }
    }

    /// Refuse `path` when its deepest ancestor that canonicalizes, at or
    /// below the root, resolves outside the root.
    fn refuse_outside_ancestor(
        &self,
        path: &Path,
        canonicalize: impl Fn(&Path) -> io::Result<PathBuf>,
    ) -> Result<(), ToolError> {
        let resolved = path
            .ancestors()
            .skip(1)
            .take_while(|ancestor| ancestor.starts_with(&self.canonical))
            .find_map(|ancestor| canonicalize(ancestor).ok());
        match resolved {
            Some(resolved) => self.contain(resolved).map(drop),
            None => Ok(()),
        }
    }

    /// Present a resolved path relative to the canonical root, with `/`
    /// separators and `.` for the root itself.
    ///
    /// # Errors
    /// Returns an access refusal outside the root, or unsupported for a path
    /// that is not valid UTF-8.
    pub fn relative(&self, resolved: &Path) -> Result<String, ToolError> {
        let root = self.selected(resolved);
        root.permitted(resolved)?;
        let below = resolved
            .strip_prefix(&root.canonical)
            .map_err(|_| outside())?;
        let resolved = plain_path(resolved);
        let relative = if std::ptr::eq(root, self) {
            below
        } else {
            &resolved
        };
        let relative = relative
            .to_str()
            .ok_or_else(|| ToolError::UnsupportedResource("path is not UTF-8".into()))?;
        Ok(if relative.is_empty() {
            ".".into()
        } else {
            slashed(relative)
        })
    }
}

/// What [`WorkspaceRoot::plain`] returns.
fn plain_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        rooted(path, |prefix| match prefix {
            Prefix::VerbatimDisk(disk) => Some(format!(r"{}:\", char::from(disk)).into()),
            Prefix::VerbatimUNC(server, share) => Some(share_root(r"\\", server, share)),
            Prefix::Verbatim(_) | Prefix::DeviceNS(_) | Prefix::UNC(..) | Prefix::Disk(_) => None,
        })
    }
    #[cfg(not(windows))]
    path.to_path_buf()
}

/// `path` as [`std::fs::canonicalize`] writes it.
fn verbatim(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        rooted(path, |prefix| match prefix {
            Prefix::Disk(disk) => {
                let disk = char::from(disk).to_ascii_uppercase();
                Some(format!(r"\\?\{disk}:\").into())
            }
            Prefix::UNC(server, share) => Some(share_root(r"\\?\UNC\", server, share)),
            Prefix::Verbatim(_)
            | Prefix::VerbatimUNC(..)
            | Prefix::VerbatimDisk(_)
            | Prefix::DeviceNS(_) => None,
        })
    }
    #[cfg(not(windows))]
    path.to_path_buf()
}

/// An absolute `path` from the root that `written` gives for its own.
#[cfg(windows)]
fn rooted(
    path: &Path,
    written: impl Fn(std::path::Prefix<'_>) -> Option<std::ffi::OsString>,
) -> PathBuf {
    let mut parts = path.components();
    let root = match parts.next() {
        Some(Component::Prefix(prefix)) if path.is_absolute() => written(prefix.kind()),
        _ => None,
    };
    let Some(root) = root else {
        return path.to_path_buf();
    };
    let mut rooted = PathBuf::from(root);
    rooted.extend(parts.filter(|part| !matches!(part, Component::RootDir)));
    rooted
}

#[cfg(windows)]
fn share_root(
    start: &str,
    server: &std::ffi::OsStr,
    share: &std::ffi::OsStr,
) -> std::ffi::OsString {
    let mut root = std::ffi::OsString::from(start);
    for part in [server, r"\".as_ref(), share, r"\".as_ref()] {
        root.push(part);
    }
    root
}

/// `path` with `/` separators, as a model writes them on every system.
fn slashed(path: &str) -> String {
    path.replace(std::path::MAIN_SEPARATOR, "/")
}

fn outside() -> ToolError {
    ToolError::AccessRefused("path is outside the workspace root".into())
}

/// Refuse a path below the root that is not relative, or whose `..`
/// components go above its start at any point.
fn stays_below(path: &Path) -> Result<(), ToolError> {
    let mut depth = 0_usize;
    for component in path.components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => depth = depth.checked_sub(1).ok_or_else(outside)?,
            Component::Prefix(_) | Component::RootDir => return Err(outside()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn lexical_escapes_are_refused_and_internal_paths_are_joined_below_the_root() {
        let root = WorkspaceRoot::new("/work/root".into(), Path::new("/alias/root/./"));
        for (inside, joined) in [
            ("a.txt", "/work/root/a.txt"),
            ("./a/../b", "/work/root/a/../b"),
            ("/work/root/a", "/work/root/a"),
            ("/work/root/a/../b", "/work/root/a/../b"),
            ("/work/root", "/work/root"),
            ("/alias/root/a", "/work/root/a"),
        ] {
            assert_eq!(root.join(inside).unwrap(), Path::new(joined), "{inside}");
        }
        for outside in [
            "..",
            "../root2",
            "a/../../x",
            "sub/../../root/x",
            "/work/root2",
            "/etc/passwd",
            "/alias",
            "/alias/root/../x",
            "/alias/root/../root/x",
            "/work/root/../root/x",
            "/work/../work/root/x",
            "/etc/../work/root/x",
        ] {
            assert!(
                matches!(root.join(outside), Err(ToolError::AccessRefused(_))),
                "{outside}"
            );
        }
        assert!(matches!(root.join(""), Err(ToolError::InvalidInput(_))));
    }

    #[cfg(unix)]
    #[test]
    fn a_host_spelling_with_dot_dot_is_not_an_alias() {
        let root = WorkspaceRoot::new("/work/root".into(), Path::new("/link/../root"));
        assert_eq!(root.alias, None);
        for outside in ["/root/a", "/link/../root/a"] {
            assert!(
                matches!(root.join(outside), Err(ToolError::AccessRefused(_))),
                "{outside}"
            );
        }
        assert!(root.join("/work/root/a").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_broad_grant_preserves_private_subtrees_and_the_most_specific_grant_wins() {
        let root = WorkspaceRoot::new("/work".into(), Path::new("/work"));
        let scratch = Path::new("/private/tmp/app/one");
        for reverse in [false, true] {
            let mut grants = [
                ("/private/tmp".into(), "/tmp".into()),
                (scratch.into(), "/tmp/app/one".into()),
            ];
            if reverse {
                grants.reverse();
            }
            let scope = root.scoped(&grants, &["/private/tmp/app".into()]);
            assert_eq!(
                scope.join("/tmp/app/one/note").unwrap(),
                scratch.join("note")
            );
            assert!(scope.join("/tmp/elsewhere").is_ok());
            assert!(scope.join("/tmp/app/two").is_err());
            assert!(scope.relative(Path::new("/private/tmp/app/two")).is_err());
            assert!(
                scope
                    .resolve(Path::new("/private/tmp/link"), "read", |_| {
                        Ok("/private/tmp/app/two".into())
                    })
                    .is_err()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn roots_excluded_directories_and_what_holds_them_are_boundaries() {
        let root = WorkspaceRoot::new("/work".into(), Path::new("/work"));
        let scope = root.scoped(
            &[("/data/shared".into(), "/data/shared".into())],
            &["/work/private".into()],
        );
        for boundary in ["/work", "/", "/work/private", "/data", "/data/shared"] {
            assert!(scope.holds_boundary(Path::new(boundary)), "{boundary}");
        }
        for inside in [
            "/work/notes",
            "/work/private-notes",
            "/work/private/notes",
            "/data/shared/report.pdf",
        ] {
            assert!(!scope.holds_boundary(Path::new(inside)), "{inside}");
        }
        assert!(!root.holds_boundary(Path::new("/work/private")));
    }

    /// A fake filesystem: `/work/root` holds `sub`, a file `sub/a.txt`,
    /// `locked`, which cannot be read, and `link`, a symbolic link to
    /// `/outside`, which holds `dir`.
    #[cfg(unix)]
    fn canonicalize(path: &Path) -> io::Result<PathBuf> {
        let resolved = match path.to_str() {
            Some("/work/root/locked") => return Err(io::ErrorKind::PermissionDenied.into()),
            Some("/work/root") => "/work/root",
            Some("/work/root/sub") => "/work/root/sub",
            Some("/work/root/sub/a.txt") => "/work/root/sub/a.txt",
            Some("/work/root/link") => "/outside",
            Some("/work/root/link/dir") => "/outside/dir",
            Some("/work/root/link/..") => "/",
            _ => return Err(io::ErrorKind::NotFound.into()),
        };
        Ok(PathBuf::from(resolved))
    }

    #[cfg(unix)]
    #[test]
    fn a_path_is_refused_when_it_or_its_deepest_resolvable_ancestor_is_outside() {
        let root = WorkspaceRoot::new("/work/root".into(), Path::new("/work/root"));
        let resolve = |input: &str| root.resolve(&root.join(input).unwrap(), "op", canonicalize);
        assert_eq!(
            resolve("sub/a.txt").unwrap(),
            Path::new("/work/root/sub/a.txt")
        );
        for outside in [
            "link",
            "link/dir",
            "link/missing",
            "link/dir/missing/x",
            "link/../x",
        ] {
            let result = resolve(outside);
            assert!(
                matches!(result, Err(ToolError::AccessRefused(_))),
                "{outside}: {result:?}"
            );
        }
        // A path that names nothing is named back as written below the root.
        for missing in ["missing", "sub/missing/x", "sub/../missing"] {
            let result = resolve(missing);
            assert!(
                matches!(&result, Err(ToolError::InvalidInput(message))
                    if *message == format!("no such file or directory: {missing}")),
                "{missing}: {result:?}"
            );
        }
        // Any other failure stays I/O.
        let result = resolve("locked");
        assert!(
            matches!(
                result,
                Err(ToolError::Io {
                    operation: "op",
                    ..
                })
            ),
            "{result:?}"
        );
    }

    /// The ancestor walk stops at the root: with no resolvable ancestor at or
    /// below it, the path is missing, not refused by judging `/`.
    #[cfg(unix)]
    #[test]
    fn the_ancestor_walk_does_not_go_above_the_root() {
        let root = WorkspaceRoot::new("/gone/root".into(), Path::new("/gone/root"));
        let result = root.resolve(&root.join("missing").unwrap(), "op", |path: &Path| {
            if path == Path::new("/") {
                Ok(PathBuf::from("/"))
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        });
        assert!(
            matches!(&result, Err(ToolError::InvalidInput(message))
                if message == "no such file or directory: missing"),
            "{result:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolved_paths_are_presented_relative_to_the_canonical_root() {
        let root = WorkspaceRoot::new("/work/root".into(), Path::new("/work/root"));
        assert_eq!(root.relative(Path::new("/work/root")).unwrap(), ".");
        assert_eq!(root.relative(Path::new("/work/root/a/b")).unwrap(), "a/b");
        assert!(matches!(
            root.relative(Path::new("/work/other")),
            Err(ToolError::AccessRefused(_))
        ));
    }

    /// `std::fs::canonicalize` and people write a Windows path in two ways.
    #[cfg(windows)]
    #[test]
    fn both_forms_of_a_windows_path_name_the_same_root() {
        let canonical = r"\\?\C:\work";
        let root = WorkspaceRoot::new(canonical.into(), Path::new("c:/work"));
        for (extra, private) in [
            (r"D:\shared", r"D:\shared\private"),
            (r"\\?\D:\shared", r"\\?\D:\shared\private"),
        ] {
            let grants = [(PathBuf::from(extra), PathBuf::from(r"D:\link"))];
            let scope = root.scoped(&grants, &[r"C:\work\state".into(), private.into()]);
            let note = Path::new(r"\\?\D:\shared\note");
            for spelled in [
                r"D:\shared\note",
                "D:/shared/note",
                r"D:\link\note",
                r"\\?\D:\shared\note",
            ] {
                assert_eq!(scope.join(spelled).unwrap(), note, "{spelled}");
            }
            assert_eq!(scope.relative(note).unwrap(), "D:/shared/note");
            let same = |path: &Path| Ok(path.to_path_buf());
            assert_eq!(scope.resolve(note, "read", same).unwrap(), note);
            for refused in [
                r"D:\shared\private\key",
                r"C:\work\state\key",
                "state/key",
                r"D:\other",
            ] {
                let error = scope.join(refused).unwrap_err().to_string();
                assert!(error.contains("outside") && !error.contains('?'), "{error}");
            }
        }
        assert_eq!(root.join("C:/work/a").unwrap(), root.join("a").unwrap());
        assert_eq!(root.relative(&root.join("a/b").unwrap()).unwrap(), "a/b");
    }

    #[cfg(windows)]
    #[test]
    fn canonical_paths_have_a_plain_form_and_back() {
        for (canonical, shown) in [
            (r"\\?\C:\work\a", r"C:\work\a"),
            (r"\\?\C:\", r"C:\"),
            (r"\\?\UNC\host\share\a", r"\\host\share\a"),
        ] {
            assert_eq!(plain_path(Path::new(canonical)).as_os_str(), shown);
            assert_eq!(verbatim(Path::new(shown)).as_os_str(), canonical);
            assert_eq!(plain_path(Path::new(shown)).as_os_str(), shown);
        }
        for kept in [r"\\?\Volume{1}\a", r"a\b", r"C:a"] {
            assert_eq!(plain_path(Path::new(kept)).as_os_str(), kept);
            assert_eq!(verbatim(Path::new(kept)).as_os_str(), kept);
        }
    }
}
