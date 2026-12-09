//! macOS through its own programs: pbcopy, pbpaste, osascript, screencapture and open.

use std::path::Path;
use std::time::Instant;

use roomkit_tools_core::ToolError;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use crate::helper::{Capture, Helper, Ran};
use crate::local::Shot;
use crate::{ActiveWindowResult, MediaAction, ScreenCaptureTarget};

/// pbcopy and pbpaste read and write the clipboard in the locale's encoding: an
/// application started from the Finder has none, and accents would be mangled.
const LOCALE: [(&str, &str); 2] = [("LANG", "en_US.UTF-8"), ("LC_ALL", "en_US.UTF-8")];

const PASTE: &str = r#"tell application "System Events" to keystroke "v" using command down"#;

/// JXA: `front(host)` returns the frontmost window not owned by the process
/// `host`, or null. Windows come front to back; without the Screen Recording
/// permission they carry no title.
macro_rules! front_window_js {
    () => {
        r#"
ObjC.import("CoreGraphics");
function front(host) {
  const options = $.kCGWindowListOptionOnScreenOnly | $.kCGWindowListExcludeDesktopElements;
  const windows = ObjC.deepUnwrap(ObjC.castRefToObject(
    $.CGWindowListCopyWindowInfo(options, $.kCGNullWindowID))) || [];
  for (const w of windows) {
    const bounds = w.kCGWindowBounds || {};
    if (w.kCGWindowLayer !== 0 || w.kCGWindowOwnerPID === host || w.kCGWindowAlpha === 0
        || !(bounds.Width >= 32 && bounds.Height >= 32)) continue;
    return { id: w.kCGWindowNumber, pid: w.kCGWindowOwnerPID,
      application: w.kCGWindowOwnerName || null, title: w.kCGWindowName || null };
  }
  return null;
}
"#
    };
}

/// The Screen Recording permission, then the frontmost window not owned by the
/// host process (argv[0]) when argv[1] is "window".
const PROBE: &str = concat!(
    "// probe",
    front_window_js!(),
    r#"
ObjC.bindFunction("CGPreflightScreenCaptureAccess", ["bool", []]);
ObjC.bindFunction("CGRequestScreenCaptureAccess", ["bool", []]);
function run(argv) {
  if (!$.CGPreflightScreenCaptureAccess()) {
    $.CGRequestScreenCaptureAccess();
    return JSON.stringify({ permitted: false });
  }
  if (argv[1] !== "window") return JSON.stringify({ permitted: true });
  return JSON.stringify({ permitted: true, window: front(Number(argv[0])) });
}
"#
);

/// The frontmost window not owned by the host process (argv[0]), asking for no
/// permission.
const FRONT: &str = concat!(
    "// front",
    front_window_js!(),
    r#"
function run(argv) {
  return JSON.stringify({ window: front(Number(argv[0])) });
}
"#
);

/// Browsers whose scripting dictionary names the front tab's address: the
/// Chromium family by `activeTab`, Safari by `currentTab`.
const CHROMIUM: [&str; 8] = [
    "Google Chrome",
    "Google Chrome Beta",
    "Google Chrome Canary",
    "Chromium",
    "Brave Browser",
    "Microsoft Edge",
    "Vivaldi",
    "Arc",
];
const SAFARI: [&str; 2] = ["Safari", "Safari Technology Preview"];

/// What only the application itself tells: the title of the front window of
/// process argv[0] through System Events when argv[2] is "title", and the
/// address of the front tab when argv[1] names a browser of kind argv[3]. Each
/// may need the person's permission; a refusal leaves it out.
const DETAILS: &str = r#"// details
function run(argv) {
  const pid = Number(argv[0]), app = argv[1], out = { title: null, url: null };
  if (argv[2] === "title") {
    try {
      out.title = Application("System Events").processes.whose({ unixId: pid })[0]
        .windows[0].name() || null;
    } catch (e) {}
  }
  try {
    if (argv[3] === "chromium") {
      const tab = Application(app).windows[0].activeTab;
      out.url = tab.url() || null;
      if (!out.title) out.title = tab.name() || null;
    } else if (argv[3] === "safari") {
      const tab = Application(app).windows[0].currentTab;
      out.url = tab.url() || null;
      if (!out.title) out.title = tab.name() || null;
    }
  } catch (e) {}
  return JSON.stringify(out);
}
"#;

/// The selected text of the focused element of the application in front,
/// through Accessibility; else Command-C, waiting up to a second for the
/// clipboard to change. Prints the way it was read ("selected", "copied" or
/// "none"), the application's name and the text, on lines of their own.
const SELECTION: &str = r#"// selection
ObjC.import("AppKit");
function run(argv) {
  const events = Application("System Events");
  let app = "";
  try {
    const process = events.processes.whose({ frontmost: true })[0];
    app = process.name();
    const text = process.attributes.byName("AXFocusedUIElement").value()
      .attributes.byName("AXSelectedText").value();
    if (typeof text === "string" && text.length > 0) return "selected\n" + app + "\n" + text;
  } catch (e) {}
  const board = $.NSPasteboard.generalPasteboard;
  const before = board.changeCount;
  events.keystroke("c", { using: "command down" });
  for (let i = 0; i < 40 && board.changeCount === before; i++) delay(0.025);
  if (board.changeCount === before) return "none\n" + app + "\n";
  const copied = board.stringForType($.NSPasteboardTypeString);
  return "copied\n" + app + "\n" + (copied.isNil() ? "" : copied.js);
}
"#;

/// Change the output volume to argv[0] and the mute to argv[1] when they are
/// not empty, then print the volume ("missing value" for an output without
/// volume control) and the mute.
const VOLUME: &str = r#"-- volume
on run argv
  set level to item 1 of argv
  set muted to item 2 of argv
  if level is not "" then set volume output volume (level as integer)
  if muted is "true" then set volume output muted true
  if muted is "false" then set volume output muted false
  set settings to get volume settings
  return ((output volume of settings) as text) & " " & ((output muted of settings) as text)
end run
"#;

/// Show the notification titled argv[0] with the message argv[1], with a sound.
const NOTIFY: &str = r#"-- notify
on run argv
  display notification (item 2 of argv) with title (item 1 of argv) sound name "Glass"
end run
"#;

/// Press and release the system media key argv[0] (`NX_KEYTYPE_*`), as the
/// keyboard does, if this process may post events (Accessibility); else ask
/// macOS to show its request. `NSEvent`'s `CGEvent` property does not bridge
/// to JXA, which hands over an empty event: `performSelector` returns the real
/// one, checked before it is posted.
const MEDIA: &str = r#"// media
ObjC.import("Cocoa");
ObjC.bindFunction("CGPreflightPostEventAccess", ["bool", []]);
ObjC.bindFunction("CGRequestPostEventAccess", ["bool", []]);
ObjC.bindFunction("CGEventGetType", ["int", ["id"]]);
ObjC.bindFunction("CGEventPost", ["void", ["int", "id"]]);
function run(argv) {
  if (!$.CGPreflightPostEventAccess()) {
    $.CGRequestPostEventAccess();
    return "refused";
  }
  const key = Number(argv[0]);
  const events = [0xa, 0xb].map((state) => $.NSEvent
    .otherEventWithTypeLocationModifierFlagsTimestampWindowNumberContextSubtypeData1Data2(
      14, $.NSMakePoint(0, 0), state << 8, 0, 0, $(), 8, (key << 16) | (state << 8), -1)
    .performSelector("CGEvent"));
  if (events.some((event) => $.CGEventGetType(event) !== 14)) return "unbuilt";
  for (const event of events) $.CGEventPost(0, event);
  return "pressed";
}
"#;

const SCREEN_PERMISSION: &str = "macOS has not given the Screen Recording permission to this application, or to the terminal that started it. Allow it in System Settings > Privacy & Security > Screen & System Audio Recording, then restart that application.";

#[derive(Debug, Deserialize)]
struct Probe {
    permitted: bool,
    window: Option<Window>,
}

#[derive(Debug, Deserialize)]
struct Window {
    id: u64,
    pid: i64,
    application: Option<String>,
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Front {
    window: Option<Window>,
}

#[derive(Debug, Default, Deserialize)]
struct Details {
    title: Option<String>,
    url: Option<String>,
}

/// What [`selected_text`] read.
#[derive(Debug)]
pub(crate) struct Selected {
    pub way: Selection,
    /// The application in front, whose selection was read.
    pub application: Option<String>,
    /// The text, cut at the byte limit.
    pub text: Vec<u8>,
    pub truncated: bool,
}

/// How [`selected_text`] read the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Selection {
    /// Accessibility gave the selected text.
    Selected,
    /// Command-C copied it: the clipboard now holds it.
    Copied,
    /// Nothing was selected.
    None,
}

fn with_locale(mut helper: Helper) -> Helper {
    for (key, value) in LOCALE {
        helper = helper.env(key, value);
    }
    helper
}

pub(crate) async fn read_clipboard(
    max: usize,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Ran, ToolError> {
    let ran = with_locale(Helper::new(
        "pbpaste",
        ["-Prefer", "txt"],
        Capture::Output(max),
    ))
    .run(deadline, cancel)
    .await?;
    failed("pbpaste", &ran)?;
    Ok(ran)
}

pub(crate) async fn write_clipboard(
    text: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    let ran = with_locale(Helper::new("pbcopy", Vec::<String>::new(), Capture::Errors))
        .stdin(text)
        .run(deadline, cancel)
        .await?;
    failed("pbcopy", &ran)
}

/// Press Command-V in the frontmost application.
pub(crate) async fn press_paste(
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<&'static str, ToolError> {
    let ran = Helper::new("osascript", ["-e", PASTE], Capture::Errors)
        .run(deadline, cancel)
        .await?;
    if ran.success() {
        return Ok("cmd+v");
    }
    Err(paste_refusal(&ran.reason()))
}

/// osascript's refusal of the paste keystroke.
fn paste_refusal(reason: &str) -> ToolError {
    keystroke_refusal(
        reason,
        "the paste keystroke",
        "The text is on the clipboard: the person can press Command-V.",
        "To paste automatically",
    )
}

/// osascript's refusal of a keystroke: a missing Accessibility or Automation
/// permission, or another failure. `manual` says what the person can do.
fn keystroke_refusal(
    reason: &str,
    keystroke: &str,
    manual: &str,
    automatically: &str,
) -> ToolError {
    let lower = reason.to_lowercase();
    let permission = [
        "not allowed",
        "not authorized",
        "(1002)",
        "(-1743)",
        "(-25211)",
    ];
    if permission.iter().any(|sign| lower.contains(sign)) {
        ToolError::AccessRefused(format!(
            "macOS refused {keystroke} ({reason}). {manual} {automatically}, allow this application in System Settings > Privacy & Security > Accessibility, and under Automation for System Events."
        ))
    } else {
        let mut sentence = keystroke.to_owned();
        if let Some(first) = sentence.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        ToolError::UnsupportedResource(format!("{sentence} failed ({reason}). {manual}"))
    }
}

/// Name the frontmost window not owned by this process and, for a browser,
/// the address of its front tab.
pub(crate) async fn active_window(
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<ActiveWindowResult, ToolError> {
    let host = std::process::id().to_string();
    let ran = Helper::new(
        "osascript",
        ["-l", "JavaScript", "-e", FRONT, host.as_str()],
        Capture::Output(64 * 1024),
    )
    .run(deadline, cancel)
    .await?;
    failed("osascript", &ran)?;
    let front: Front = serde_json::from_slice(&ran.stdout).map_err(|_| {
        ToolError::UnsupportedResource("macOS returned an unreadable window list".into())
    })?;
    let Some(window) = front.window else {
        return Ok(ActiveWindowResult {
            application: None,
            title: None,
            url: None,
        });
    };
    let mut result = ActiveWindowResult {
        application: window.application,
        title: window.title.filter(|title| !title.is_empty()),
        url: None,
    };
    let kind = match result.application.as_deref() {
        Some(name) if CHROMIUM.contains(&name) => "chromium",
        Some(name) if SAFARI.contains(&name) => "safari",
        _ => "",
    };
    if result.title.is_some() && kind.is_empty() {
        return Ok(result);
    }
    // System Events and the browser may first ask the person's permission: a
    // refusal, or no answer before the deadline, leaves what they tell out.
    let pid = window.pid.to_string();
    let application = result.application.clone().unwrap_or_default();
    let title = if result.title.is_none() { "title" } else { "" };
    let details = Helper::new(
        "osascript",
        [
            "-l",
            "JavaScript",
            "-e",
            DETAILS,
            pid.as_str(),
            application.as_str(),
            title,
            kind,
        ],
        Capture::Output(64 * 1024),
    )
    .run(deadline, cancel)
    .await;
    let details = match details {
        Err(ToolError::Cancelled) => return Err(ToolError::Cancelled),
        Ok(ran) if ran.success() => serde_json::from_slice(&ran.stdout).unwrap_or_default(),
        Ok(_) | Err(_) => Details::default(),
    };
    result.title = result
        .title
        .or(details.title.filter(|title| !title.is_empty()));
    result.url = details.url.filter(|url| !url.is_empty());
    Ok(result)
}

/// Read the selection, through Accessibility or by copying it.
pub(crate) async fn selected_text(
    max: usize,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Selected, ToolError> {
    // Room for the way and the application's name before the text.
    let ran = Helper::new(
        "osascript",
        ["-l", "JavaScript", "-e", SELECTION],
        Capture::Output(max.saturating_add(1024)),
    )
    .run(deadline, cancel)
    .await?;
    if !ran.success() {
        return Err(keystroke_refusal(
            &ran.reason(),
            "the copy keystroke that reads the selection",
            "The person can copy the selection with Command-C, then ask to read the clipboard.",
            "To read the selection",
        ));
    }
    Ok(parse_selection(ran.stdout, ran.stdout_truncated, max))
}

/// The selection script's output: the way, the application and the text.
fn parse_selection(mut stdout: Vec<u8>, truncated: bool, max: usize) -> Selected {
    if !truncated && stdout.last() == Some(&b'\n') {
        // osascript ends its result with a newline.
        stdout.pop();
    }
    let mut parts = stdout.splitn(3, |&byte| byte == b'\n');
    let way = match parts.next() {
        Some(b"selected") => Selection::Selected,
        Some(b"copied") => Selection::Copied,
        _ => Selection::None,
    };
    let application = parts
        .next()
        .map(|name| String::from_utf8_lossy(name).trim().to_owned())
        .filter(|name| !name.is_empty());
    let mut text = parts.next().map(<[u8]>::to_vec).unwrap_or_default();
    let over = text.len() > max;
    text.truncate(max);
    Selected {
        way,
        application,
        text,
        truncated: truncated || over,
    }
}

/// Change the output volume and mute as asked, then read them.
pub(crate) async fn audio_volume(
    level: Option<u8>,
    muted: Option<bool>,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(u8, bool), ToolError> {
    let level = level.map(|level| level.to_string()).unwrap_or_default();
    let muted = muted.map(|muted| muted.to_string()).unwrap_or_default();
    let ran = Helper::new(
        "osascript",
        ["-e", VOLUME, level.as_str(), muted.as_str()],
        Capture::Output(256),
    )
    .run(deadline, cancel)
    .await?;
    failed("osascript", &ran)?;
    parse_volume(&String::from_utf8_lossy(&ran.stdout))
}

/// The volume script's "56 false", or a device without volume control.
fn parse_volume(text: &str) -> Result<(u8, bool), ToolError> {
    let mut words = text.split_whitespace();
    let level = words.next().and_then(|word| word.parse::<u8>().ok());
    let muted = text.trim_end().ends_with("true");
    match level {
        Some(level) => Ok((level.min(100), muted)),
        None => Err(ToolError::UnsupportedResource(
            "The current output device has no volume control.".into(),
        )),
    }
}

/// Press a media key system-wide, for whichever application plays.
pub(crate) async fn control_media(
    action: MediaAction,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    // NX_KEYTYPE_PLAY, NX_KEYTYPE_NEXT and NX_KEYTYPE_PREVIOUS.
    let key = match action {
        MediaAction::PlayPause => "16",
        MediaAction::Next => "17",
        MediaAction::Previous => "18",
    };
    let ran = Helper::new(
        "osascript",
        ["-l", "JavaScript", "-e", MEDIA, key],
        Capture::Output(64),
    )
    .run(deadline, cancel)
    .await?;
    failed("osascript", &ran)?;
    media_outcome(&String::from_utf8_lossy(&ran.stdout))
}

/// The media script's answer: pressed, refused, or an event macOS did not build.
fn media_outcome(answer: &str) -> Result<(), ToolError> {
    match answer.trim() {
        "pressed" => Ok(()),
        "refused" => Err(ToolError::AccessRefused(
            "macOS does not let this application press keys. Allow it, or the terminal that started it, in System Settings > Privacy & Security > Accessibility.".into(),
        )),
        other => Err(ToolError::UnsupportedResource(format!(
            "macOS did not press the media key ({other})."
        ))),
    }
}

pub(crate) async fn capture(
    target: ScreenCaptureTarget,
    file: &Path,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Shot, ToolError> {
    let mode = match target {
        ScreenCaptureTarget::Window => "window",
        ScreenCaptureTarget::Screen => "screen",
    };
    let host = std::process::id().to_string();
    let ran = Helper::new(
        "osascript",
        ["-l", "JavaScript", "-e", PROBE, host.as_str(), mode],
        Capture::Output(64 * 1024),
    )
    .run(deadline, cancel)
    .await?;
    failed("osascript", &ran)?;
    let probe: Probe = serde_json::from_slice(&ran.stdout).map_err(|_| {
        ToolError::UnsupportedResource("macOS returned an unreadable window list".into())
    })?;
    if !probe.permitted {
        return Err(ToolError::AccessRefused(SCREEN_PERMISSION.into()));
    }
    let output = file.to_string_lossy().into_owned();
    let (args, shot) = match target {
        ScreenCaptureTarget::Screen => (
            vec!["-x".into(), "-m".into(), "-t".into(), "png".into(), output],
            Shot::default(),
        ),
        ScreenCaptureTarget::Window => {
            let window = probe.window.ok_or_else(|| {
                ToolError::UnsupportedResource(
                    "No window is open besides this application's own; capture target \"screen\" instead.".into(),
                )
            })?;
            (
                vec![
                    "-x".into(),
                    "-o".into(),
                    "-t".into(),
                    "png".into(),
                    "-l".into(),
                    window.id.to_string(),
                    output,
                ],
                Shot {
                    application: window.application,
                    title: window.title.filter(|title| !title.is_empty()),
                },
            )
        }
    };
    let ran = Helper::new("screencapture", args, Capture::Errors)
        .run(deadline, cancel)
        .await?;
    failed("screencapture", &ran)?;
    Ok(shot)
}

/// Show a notification with a sound.
pub(crate) async fn notify(
    title: &str,
    message: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    let ran = Helper::new("osascript", ["-e", NOTIFY, title, message], Capture::Errors)
        .run(deadline, cancel)
        .await?;
    failed("osascript", &ran)
}

/// Run the person's shortcut `name` with the text file `input`, which holds
/// a timer's length in seconds.
pub(crate) async fn run_shortcut(
    name: &str,
    input: &Path,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    let input = input.to_string_lossy();
    let ran = Helper::new(
        "shortcuts",
        ["run", name, "--input-path", input.as_ref()],
        Capture::Errors,
    )
    .run(deadline, cancel)
    .await?;
    if ran.success() {
        return Ok(());
    }
    // Its message is in the system's language: it is passed on as is.
    Err(ToolError::UnsupportedResource(format!(
        "The shortcut \"{name}\" did not start the timer ({}). The desktop guide says how to create it.",
        ran.reason()
    )))
}

/// Open a bundle, a URL, or a URL in a bundle.
pub(crate) async fn open(
    bundle: Option<&Path>,
    url: Option<&str>,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    let mut args = Vec::new();
    if let Some(bundle) = bundle {
        args.push("-a".to_owned());
        args.push(bundle.to_string_lossy().into_owned());
    }
    args.extend(url.map(str::to_owned));
    let ran = Helper::new("open", args, Capture::Errors)
        .run(deadline, cancel)
        .await?;
    failed("open", &ran)
}

fn failed(program: &str, ran: &Ran) -> Result<(), ToolError> {
    if ran.success() {
        return Ok(());
    }
    let reason = ran.reason();
    Err(ToolError::UnsupportedResource(if reason.is_empty() {
        format!("{program} failed")
    } else {
        format!("{program} failed: {reason}")
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_permission_refusal_says_where_to_allow_it_and_that_the_text_is_kept() {
        let refused = paste_refusal(
            "execution error: System Events got an error: osascript is not allowed to send keystrokes. (1002)",
        );
        let ToolError::AccessRefused(message) = refused else {
            panic!("expected a refusal, got {refused:?}");
        };
        assert!(message.contains("Accessibility") && message.contains("Command-V"));
        let other = paste_refusal("execution error: something else (-1)");
        assert!(matches!(other, ToolError::UnsupportedResource(ref m) if m.contains("Command-V")));
    }

    #[test]
    fn the_probe_reads_a_window_or_its_absence() {
        let probe: Probe = serde_json::from_str(
            r#"{"permitted":true,"window":{"id":56,"pid":9,"application":"iTerm2","title":null}}"#,
        )
        .unwrap();
        let window = probe.window.unwrap();
        assert_eq!(
            (window.id, window.application.as_deref()),
            (56, Some("iTerm2"))
        );
        let refused: Probe = serde_json::from_str(r#"{"permitted":false}"#).unwrap();
        assert!(!refused.permitted && refused.window.is_none());
    }

    /// Each script compiles: `osacompile` checks the syntax without running it.
    #[cfg(target_os = "macos")]
    #[test]
    fn every_script_compiles() {
        let folder = tempfile::tempdir().unwrap();
        let output = folder.path().join("script.scpt");
        let scripts = [
            ("JavaScript", PROBE),
            ("JavaScript", FRONT),
            ("JavaScript", DETAILS),
            ("JavaScript", SELECTION),
            ("JavaScript", MEDIA),
            ("AppleScript", VOLUME),
            ("AppleScript", NOTIFY),
            ("AppleScript", PASTE),
        ];
        for (language, script) in scripts {
            let compiled = std::process::Command::new("osacompile")
                .args(["-l", language, "-e", script, "-o"])
                .arg(&output)
                .output()
                .unwrap();
            assert!(
                compiled.status.success(),
                "{}\n{script}",
                String::from_utf8_lossy(&compiled.stderr)
            );
        }
    }

    #[test]
    fn the_selection_names_its_application_and_keeps_its_lines() {
        let read = parse_selection(b"selected\nNotes\nfirst\nsecond\n".to_vec(), false, 100);
        assert_eq!(
            (read.way, read.application.as_deref(), read.text.as_slice()),
            (
                Selection::Selected,
                Some("Notes"),
                b"first\nsecond".as_slice()
            )
        );
        let none = parse_selection(b"none\niTerm2\n\n".to_vec(), false, 100);
        assert_eq!(
            (none.way, none.application.as_deref(), none.text.len()),
            (Selection::None, Some("iTerm2"), 0)
        );
        let cut = parse_selection(b"copied\nSafari\nabcdef".to_vec(), false, 4);
        assert!(cut.truncated && cut.text == b"abcd");
        let unnamed = parse_selection(b"none\n\n\n".to_vec(), false, 4);
        assert_eq!(unnamed.application, None);
    }

    #[test]
    fn a_media_key_is_reported_pressed_only_when_it_was() {
        assert!(media_outcome("pressed\n").is_ok());
        assert!(matches!(
            media_outcome("refused\n"),
            Err(ToolError::AccessRefused(_))
        ));
        assert!(matches!(
            media_outcome("unbuilt\n"),
            Err(ToolError::UnsupportedResource(_))
        ));
    }

    #[test]
    fn the_volume_is_read_or_reported_missing() {
        assert_eq!(parse_volume("56 false\n").unwrap(), (56, false));
        assert_eq!(parse_volume("0 true\n").unwrap(), (0, true));
        assert!(matches!(
            parse_volume("missing value false\n"),
            Err(ToolError::UnsupportedResource(_))
        ));
    }

    #[test]
    fn a_refused_copy_keystroke_says_how_to_copy_by_hand() {
        let refused = keystroke_refusal(
            "osascript is not allowed to send keystrokes. (1002)",
            "the copy keystroke that reads the selection",
            "The person can copy the selection with Command-C, then ask to read the clipboard.",
            "To read the selection",
        );
        let ToolError::AccessRefused(message) = refused else {
            panic!("expected a refusal, got {refused:?}");
        };
        assert!(
            message.contains("To read the selection, allow"),
            "{message}"
        );
        let other = keystroke_refusal("boom", "the copy keystroke", "By hand.", "To copy");
        assert!(
            matches!(other, ToolError::UnsupportedResource(ref m) if m.starts_with("The copy keystroke failed")),
            "{other:?}"
        );
    }
}
