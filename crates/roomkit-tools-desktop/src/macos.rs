//! macOS through its own programs: pbcopy, pbpaste, osascript, screencapture and open.

use std::path::Path;
use std::time::Instant;

use roomkit_tools_core::ToolError;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use crate::ScreenCaptureTarget;
use crate::helper::{Capture, Helper, Ran};
use crate::local::Shot;

/// pbcopy and pbpaste read and write the clipboard in the locale's encoding: an
/// application started from the Finder has none, and accents would be mangled.
const LOCALE: [(&str, &str); 2] = [("LANG", "en_US.UTF-8"), ("LC_ALL", "en_US.UTF-8")];

const PASTE: &str = r#"tell application "System Events" to keystroke "v" using command down"#;

/// The Screen Recording permission, then the frontmost window not owned by the
/// host process (argv[0]) when argv[1] is "window". Windows come front to back.
const PROBE: &str = r#"
ObjC.import("CoreGraphics");
ObjC.bindFunction("CGPreflightScreenCaptureAccess", ["bool", []]);
ObjC.bindFunction("CGRequestScreenCaptureAccess", ["bool", []]);
function run(argv) {
  if (!$.CGPreflightScreenCaptureAccess()) {
    $.CGRequestScreenCaptureAccess();
    return JSON.stringify({ permitted: false });
  }
  if (argv[1] !== "window") return JSON.stringify({ permitted: true });
  const host = Number(argv[0]);
  const options = $.kCGWindowListOptionOnScreenOnly | $.kCGWindowListExcludeDesktopElements;
  const windows = ObjC.deepUnwrap(ObjC.castRefToObject(
    $.CGWindowListCopyWindowInfo(options, $.kCGNullWindowID))) || [];
  for (const w of windows) {
    const bounds = w.kCGWindowBounds || {};
    if (w.kCGWindowLayer !== 0 || w.kCGWindowOwnerPID === host || w.kCGWindowAlpha === 0
        || !(bounds.Width >= 32 && bounds.Height >= 32)) continue;
    return JSON.stringify({ permitted: true, window: {
      id: w.kCGWindowNumber, application: w.kCGWindowOwnerName || null,
      title: w.kCGWindowName || null } });
  }
  return JSON.stringify({ permitted: true, window: null });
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
    application: Option<String>,
    title: Option<String>,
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

/// osascript's refusal: missing Accessibility or Automation permission, or another failure.
fn paste_refusal(reason: &str) -> ToolError {
    const MANUAL: &str = "The text is on the clipboard: the person can press Command-V.";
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
            "macOS refused the paste keystroke ({reason}). {MANUAL} To paste automatically, allow this application in System Settings > Privacy & Security > Accessibility, and under Automation for System Events."
        ))
    } else {
        ToolError::UnsupportedResource(format!("The paste keystroke failed ({reason}). {MANUAL}"))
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
            r#"{"permitted":true,"window":{"id":56,"application":"iTerm2","title":null}}"#,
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
}
