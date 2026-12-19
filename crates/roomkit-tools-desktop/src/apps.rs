//! Installed applications: macOS bundles, Linux desktop entries and the Windows
//! Start menu, and name lookup.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use roomkit_tools_core::ToolError;

/// Applications kept while scanning, before the listing's own bound.
const MAX_SCANNED: usize = 4096;
/// Bytes of a desktop entry read: its [Desktop Entry] group comes first.
const MAX_ENTRY_BYTES: u64 = 64 * 1024;
/// Directory levels below an `applications` directory that are read.
const MAX_DEPTH: usize = 3;

/// An installed application and how it is started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct App {
    pub name: String,
    pub launch: Launch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Launch {
    /// A macOS application bundle.
    Bundle(PathBuf),
    /// A Linux desktop entry: its desktop file ID and its path.
    Desktop { id: String, path: PathBuf },
    /// A Windows Start menu application, by its application ID.
    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "only Windows builds start these")
    )]
    StartApp(String),
}

/// The macOS application folders, in precedence order.
pub(crate) fn macos_apps(home: Option<&Path>) -> Vec<App> {
    let mut folders: Vec<PathBuf> = [
        "/Applications",
        "/Applications/Utilities",
        "/System/Applications",
        "/System/Applications/Utilities",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = home {
        folders.push(home.join("Applications"));
    }
    let mut apps = Vec::new();
    for folder in folders {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        let mut bundles: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "app"))
            .collect();
        bundles.sort();
        for path in bundles {
            if let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) {
                apps.push(App {
                    name: name.to_owned(),
                    launch: Launch::Bundle(path.clone()),
                });
            }
        }
    }
    let finder = PathBuf::from("/System/Library/CoreServices/Finder.app");
    if finder.exists() {
        apps.push(App {
            name: "Finder".into(),
            launch: Launch::Bundle(finder),
        });
    }
    #[cfg(target_os = "macos")]
    if objc2::available!(macos = 15.4) {
        // The host interpreter may use English even when Finder uses another language.
        // Request the user's languages explicitly. Reading InfoPlist loads no app code.
        use objc2_foundation::{NSBundle, NSLocale, NSString};
        let languages = NSLocale::preferredLanguages();
        let table = NSString::from_str("InfoPlist");
        let keys = ["CFBundleDisplayName", "CFBundleName"].map(NSString::from_str);
        return with_display_names(apps, |path| {
            let bundle = NSBundle::bundleWithPath(&NSString::from_str(path.to_str()?))?;
            keys.iter().find_map(|key| {
                let name = bundle.localizedStringForKey_value_table_localizations(
                    key,
                    None,
                    Some(&table),
                    &languages,
                );
                (name != *key).then(|| name.to_string())
            })
        });
    }
    unique(apps)
}

/// Keep bundle names addressable. An alias must identify exactly one bundle
/// and must never take precedence over an existing application name.
#[cfg(any(target_os = "macos", test))]
fn with_display_names(mut apps: Vec<App>, display: impl Fn(&Path) -> Option<String>) -> Vec<App> {
    let mut aliases = std::collections::HashMap::new();
    for app in &apps {
        let Launch::Bundle(path) = &app.launch else {
            continue;
        };
        let Some(name) = display(path) else { continue };
        if name.trim().is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
            continue;
        }
        aliases
            .entry(normalize(&name))
            .and_modify(|v| *v = None)
            .or_insert_with(|| {
                Some(App {
                    name,
                    launch: app.launch.clone(),
                })
            });
    }
    for app in &apps {
        aliases.remove(&normalize(&app.name));
    }
    apps.extend(aliases.into_values().flatten());
    unique(apps)
}

/// The Start menu's applications from `Get-StartApps` lines, "name<TAB>ID".
#[cfg_attr(
    not(any(windows, test)),
    expect(dead_code, reason = "only Windows builds list the Start menu")
)]
pub(crate) fn windows_apps(listing: &str) -> Vec<App> {
    let apps = listing
        .lines()
        .filter_map(|line| {
            let (name, id) = line.trim_end_matches('\r').split_once('\t')?;
            let (name, id) = (name.trim(), id.trim());
            (!name.is_empty() && !id.is_empty()).then(|| App {
                name: name.to_owned(),
                launch: Launch::StartApp(id.to_owned()),
            })
        })
        .take(MAX_SCANNED)
        .collect();
    unique(apps)
}

/// The XDG data directories' desktop entries, the first of an ID taking precedence.
pub(crate) fn linux_apps(
    data_home: Option<&str>,
    data_dirs: Option<&str>,
    home: Option<&Path>,
) -> Vec<App> {
    let mut roots = Vec::new();
    match data_home.filter(|dir| !dir.is_empty()) {
        Some(dir) => roots.push(PathBuf::from(dir)),
        None => roots.extend(home.map(|home| home.join(".local/share"))),
    }
    let dirs = data_dirs
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or("/usr/local/share:/usr/share");
    roots.extend(
        dirs.split(':')
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from),
    );
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for root in roots {
        let base = root.join("applications");
        let mut files = Vec::new();
        desktop_files(&base, 0, &mut files);
        files.sort();
        for path in files {
            let Some(id) = desktop_id(&base, &path) else {
                continue;
            };
            // A user's entry masks the system's of the same ID, hidden or not.
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(name) = read_entry(&path).as_deref().and_then(entry_name) {
                apps.push(App {
                    name,
                    launch: Launch::Desktop { id, path },
                });
            }
            if apps.len() >= MAX_SCANNED {
                return unique(apps);
            }
        }
    }
    unique(apps)
}

fn desktop_files(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && depth < MAX_DEPTH {
            desktop_files(&path, depth + 1, files);
        } else if path.extension().is_some_and(|ext| ext == "desktop") {
            files.push(path);
        }
        if files.len() >= MAX_SCANNED {
            return;
        }
    }
}

/// The desktop file ID: the path below `applications`, `/` replaced by `-`.
fn desktop_id(base: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(base).ok()?;
    let parts: Option<Vec<&str>> = relative.iter().map(|part| part.to_str()).collect();
    Some(parts?.join("-"))
}

fn read_entry(path: &Path) -> Option<String> {
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_ENTRY_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// The name a visible application entry shows; none for hidden entries and non-applications.
pub(crate) fn entry_name(text: &str) -> Option<String> {
    let mut in_entry = false;
    let mut name = None;
    let mut application = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            if in_entry {
                break;
            }
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match (key.trim(), value.trim()) {
            ("Type", kind) => application = kind == "Application",
            ("Name", value) if !value.is_empty() => name = Some(value.to_owned()),
            ("NoDisplay" | "Hidden", "true") => return None,
            _ => {}
        }
    }
    name.filter(|_| application)
}

/// Keep the first application of each name, then sort by name.
fn unique(apps: Vec<App>) -> Vec<App> {
    let mut names = HashSet::new();
    let mut kept: Vec<App> = apps
        .into_iter()
        .filter(|app| names.insert(app.name.to_lowercase()))
        .collect();
    kept.sort_by_cached_key(|app| app.name.to_lowercase());
    kept
}

/// The installed application a person or a model means: the exact name, case
/// ignored, or else the only name containing the request.
pub(crate) fn resolve<'a>(apps: &'a [App], requested: &str) -> Result<&'a App, ToolError> {
    let wanted = normalize(requested);
    if wanted.is_empty() {
        return Err(ToolError::InvalidInput(
            "The application name is empty.".into(),
        ));
    }
    if let Some(app) = apps.iter().find(|app| normalize(&app.name) == wanted) {
        return Ok(app);
    }
    let mut bundles = HashSet::new();
    let partial: Vec<&App> = apps
        .iter()
        .filter(|app| normalize(&app.name).contains(&wanted))
        .filter(|app| match &app.launch {
            Launch::Bundle(path) => bundles.insert(path),
            Launch::Desktop { .. } | Launch::StartApp(_) => true,
        })
        .collect();
    match partial.as_slice() {
        [app] => Ok(app),
        [] => Err(ToolError::InvalidInput(format!(
            "No installed application is named \"{}\"; app_list lists them.",
            requested.trim()
        ))),
        several => {
            let names: Vec<&str> = several
                .iter()
                .take(8)
                .map(|app| app.name.as_str())
                .collect();
            Err(ToolError::InvalidInput(format!(
                "\"{}\" matches several applications: {}. Give the full name.",
                requested.trim(),
                names.join(", ")
            )))
        }
    }
}

fn normalize(name: &str) -> String {
    let name = name.trim();
    let name = name.strip_suffix(".app").unwrap_or(name);
    name.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> App {
        App {
            name: name.into(),
            launch: Launch::Bundle(PathBuf::from(format!("/Applications/{name}.app"))),
        }
    }

    #[test]
    fn localized_aliases_keep_exact_names_and_do_not_create_ambiguity() {
        let apps = with_display_names(vec![app("Reader"), app("Mail")], |path| {
            Some(
                if path.ends_with("Reader.app") {
                    "Reader FR"
                } else {
                    "Reader"
                }
                .into(),
            )
        });
        let original = resolve(&apps, "Reader").unwrap();
        assert_eq!(original.launch, app("Reader").launch);
        assert_eq!(resolve(&apps, "Reader FR").unwrap().launch, original.launch);
        assert_eq!(resolve(&apps, "Read").unwrap().launch, original.launch);
        let duplicates = with_display_names(vec![app("One"), app("Two")], |_| Some("Both".into()));
        assert!(resolve(&duplicates, "Both").is_err());
    }

    #[test]
    fn the_windows_start_menu_lists_names_and_ids() {
        let listing = "Google Chrome\tChrome\r\nCalculatrice\tMicrosoft.WindowsCalculator_8wekyb3d8bbwe!App\r\n\
                       \tno name\r\nno id\t\r\nGoogle Chrome\tChrome\r\n";
        let apps = windows_apps(listing);
        let names: Vec<&str> = apps.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(names, ["Calculatrice", "Google Chrome"]);
        assert_eq!(
            apps.last().map(|app| &app.launch),
            Some(&Launch::StartApp("Chrome".into()))
        );
        assert_eq!(resolve(&apps, "calculatrice").unwrap().name, "Calculatrice");
    }

    #[test]
    fn resolve_prefers_the_exact_name_then_a_single_partial_match() {
        let apps = vec![
            app("Google Chrome"),
            app("Chrome Remote Desktop"),
            app("Notes"),
        ];
        assert_eq!(resolve(&apps, "notes").unwrap().name, "Notes");
        assert_eq!(resolve(&apps, "Notes.app").unwrap().name, "Notes");
        assert_eq!(
            resolve(&apps, " google chrome ").unwrap().name,
            "Google Chrome"
        );
        let several = resolve(&apps, "chrome").unwrap_err().to_string();
        assert!(
            several.contains("Google Chrome, Chrome Remote Desktop"),
            "{several}"
        );
        let none = resolve(&apps, "Safari").unwrap_err().to_string();
        assert!(none.contains("app_list"), "{none}");
        assert!(resolve(&apps, "  ").is_err());
    }

    #[test]
    fn a_desktop_entry_names_visible_applications_only() {
        let visible = "[Desktop Entry]\nType=Application\nName=Firefox\nName[fr]=Firefox FR\n[Desktop Action new]\nName=New Window\n";
        assert_eq!(entry_name(visible).as_deref(), Some("Firefox"));
        assert_eq!(
            entry_name("[Desktop Entry]\nType=Application\nName=X\nNoDisplay=true\n"),
            None
        );
        assert_eq!(entry_name("[Desktop Entry]\nType=Link\nName=Docs\n"), None);
        assert_eq!(entry_name("[Other]\nType=Application\nName=X\n"), None);
    }

    #[test]
    fn linux_entries_follow_xdg_precedence_and_ids() {
        let home = tempfile::tempdir().unwrap();
        let system = tempfile::tempdir().unwrap();
        let user_apps = home.path().join(".local/share/applications");
        let system_apps = system.path().join("applications/vendor");
        std::fs::create_dir_all(&user_apps).unwrap();
        std::fs::create_dir_all(&system_apps).unwrap();
        // The user's entry hides the system's entry of the same ID.
        std::fs::write(
            user_apps.join("vendor-editor.desktop"),
            "[Desktop Entry]\nType=Application\nName=Editor\nHidden=true\n",
        )
        .unwrap();
        std::fs::write(
            system_apps.join("editor.desktop"),
            "[Desktop Entry]\nType=Application\nName=Editor\n",
        )
        .unwrap();
        std::fs::write(
            system_apps.join("browser.desktop"),
            "[Desktop Entry]\nType=Application\nName=Browser\n",
        )
        .unwrap();
        let dirs = system.path().to_str().unwrap().to_owned();
        let apps = linux_apps(None, Some(&dirs), Some(home.path()));
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Browser");
        assert!(
            matches!(&apps[0].launch, Launch::Desktop { id, .. } if id == "vendor-browser.desktop")
        );
    }
}
