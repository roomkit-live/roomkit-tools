//! Linux desktops through their helper programs: X11 (`xclip`, `xdotool`, `xprop`,
//! `maim` or `import`) and wlroots Wayland compositors (`wl-copy`, `wl-paste`,
//! `wtype`, `grim`).

use std::path::Path;
use std::time::Instant;

use roomkit_tools_core::ToolError;
use tokio_util::sync::CancellationToken;

use crate::ScreenCaptureTarget;
use crate::helper::{Capture, Helper, Ran};
use crate::local::{Session, Shot};

const MANUAL: &str = "The text is on the clipboard: the person can press Ctrl+V.";

/// X11 terminal classes (`WM_CLASS` instance or class) that paste on Ctrl+Shift+V,
/// where Ctrl+V sends a literal ^V. Compared exactly: a substring test would let
/// "st" match nearly every application.
const TERMINAL_CLASSES: [&str; 13] = [
    "alacritty",
    "claude",
    "foot",
    "kitty",
    "konsole",
    "sakura",
    "st",
    "st-256color",
    "terminator",
    "tilix",
    "urxvt",
    "wezterm",
    "xterm",
];

pub(crate) async fn read_clipboard(
    session: Session,
    max: usize,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Ran, ToolError> {
    let helper = match session {
        Session::Wayland => Helper::new(
            "wl-paste",
            ["--no-newline", "--type", "text"],
            Capture::Output(max),
        ),
        Session::X11 | Session::MacOs => Helper::new(
            "xclip",
            ["-selection", "clipboard", "-out", "-target", "UTF8_STRING"],
            Capture::Output(max),
        ),
    };
    // Both refuse an empty clipboard ("Nothing is copied", "target ... not
    // available"): that is a clipboard holding no text, not a failure.
    let mut ran = helper.run(deadline, cancel).await?;
    if !ran.success() {
        ran.stdout.clear();
        ran.stdout_truncated = false;
    }
    Ok(ran)
}

pub(crate) async fn write_clipboard(
    session: Session,
    text: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    // Each forks a process that serves the clipboard after this one exits.
    let helper = match session {
        Session::Wayland => Helper::new(
            "wl-copy",
            ["--type", "text/plain;charset=utf-8"],
            Capture::Nothing,
        ),
        Session::X11 | Session::MacOs => Helper::new(
            "xclip",
            ["-selection", "clipboard", "-in"],
            Capture::Nothing,
        ),
    };
    let ran = helper.stdin(text).run(deadline, cancel).await?;
    if ran.success() {
        Ok(())
    } else {
        Err(ToolError::UnsupportedResource(
            "The clipboard refused the text.".into(),
        ))
    }
}

/// Press the paste shortcut in the focused window.
pub(crate) async fn press_paste(
    session: Session,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<&'static str, ToolError> {
    match session {
        Session::Wayland => {
            let ran = Helper::new("wtype", ["-M", "ctrl", "v", "-m", "ctrl"], Capture::Errors)
                .run(deadline, cancel)
                .await?;
            if ran.success() {
                return Ok("ctrl+v");
            }
            // GNOME and KDE have no virtual keyboard protocol: wtype says so.
            Err(ToolError::UnsupportedResource(format!(
                "This Wayland desktop refused the paste keystroke ({}). {MANUAL}",
                ran.reason()
            )))
        }
        Session::X11 | Session::MacOs => {
            let keys = if focused_terminal(deadline, cancel).await? {
                "ctrl+shift+v"
            } else {
                "ctrl+v"
            };
            let ran = Helper::new(
                "xdotool",
                ["key", "--clearmodifiers", keys],
                Capture::Errors,
            )
            .run(deadline, cancel)
            .await?;
            if ran.success() {
                Ok(keys)
            } else {
                Err(ToolError::UnsupportedResource(format!(
                    "xdotool could not press the paste keystroke ({}). {MANUAL}",
                    ran.reason()
                )))
            }
        }
    }
}

async fn focused_terminal(
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<bool, ToolError> {
    let Some(window) = active_window(deadline, cancel).await? else {
        return Ok(false);
    };
    Ok(is_terminal_class(
        &window_classes(&window, deadline, cancel).await?,
    ))
}

async fn active_window(
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Option<String>, ToolError> {
    let ran = Helper::new("xdotool", ["getactivewindow"], Capture::Output(64))
        .run(deadline, cancel)
        .await?;
    let window = String::from_utf8_lossy(&ran.stdout).trim().to_owned();
    Ok(
        (ran.success() && !window.is_empty() && window.bytes().all(|b| b.is_ascii_digit()))
            .then_some(window),
    )
}

async fn window_classes(
    window: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Vec<String>, ToolError> {
    let ran = Helper::new("xprop", ["-id", window, "WM_CLASS"], Capture::Output(4096))
        .run(deadline, cancel)
        .await?;
    Ok(parse_wm_class(&String::from_utf8_lossy(&ran.stdout)))
}

/// The quoted values of an `xprop WM_CLASS` line, in order.
pub(crate) fn parse_wm_class(line: &str) -> Vec<String> {
    let Some((_, values)) = line.split_once('=') else {
        return Vec::new();
    };
    values
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// Whether a `WM_CLASS` value names a terminal emulator.
pub(crate) fn is_terminal_class(values: &[String]) -> bool {
    values.iter().any(|value| {
        let lower = value.to_lowercase();
        // Reverse-DNS classes keep their last part: org.wezfurlong.wezterm.
        let name = lower.rsplit('.').next().unwrap_or_default();
        // The suffix covers the *-terminal family (gnome-, xfce4-, mate-, ...).
        TERMINAL_CLASSES.contains(&name) || name.ends_with("terminal")
    })
}

pub(crate) async fn capture(
    session: Session,
    target: ScreenCaptureTarget,
    file: &Path,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Shot, ToolError> {
    let output = file.to_string_lossy().into_owned();
    match (session, target) {
        (Session::Wayland, ScreenCaptureTarget::Screen) => {
            let ran = Helper::new("grim", ["-t", "png", output.as_str()], Capture::Errors)
                .run(deadline, cancel)
                .await?;
            capture_failed("grim", &ran)?;
            Ok(Shot::default())
        }
        (Session::Wayland, ScreenCaptureTarget::Window) => Err(ToolError::UnsupportedResource(
            "Capturing the focused window is not supported on Wayland yet; capture target \"screen\" instead."
                .into(),
        )),
        (Session::X11 | Session::MacOs, ScreenCaptureTarget::Screen) => {
            x11_grab(None, &output, deadline, cancel).await?;
            Ok(Shot::default())
        }
        (Session::X11 | Session::MacOs, ScreenCaptureTarget::Window) => {
            let window = active_window(deadline, cancel).await?.ok_or_else(|| {
                ToolError::UnsupportedResource(
                    "No window has the focus; capture target \"screen\" instead.".into(),
                )
            })?;
            let classes = window_classes(&window, deadline, cancel).await?;
            let title = Helper::new("xdotool", ["getwindowname", window.as_str()], Capture::Output(4096))
                .run(deadline, cancel)
                .await?;
            let title = String::from_utf8_lossy(&title.stdout).trim().to_owned();
            x11_grab(Some(&window), &output, deadline, cancel).await?;
            Ok(Shot {
                application: classes.last().cloned(),
                title: (!title.is_empty()).then_some(title),
            })
        }
    }
}

/// `maim`, or `import` (`ImageMagick`) when `maim` is not installed.
async fn x11_grab(
    window: Option<&str>,
    output: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    let mut maim = vec!["--format".to_owned(), "png".to_owned()];
    if let Some(window) = window {
        maim.extend(["--window".to_owned(), window.to_owned()]);
    }
    maim.push(output.to_owned());
    match Helper::new("maim", maim, Capture::Errors)
        .run(deadline, cancel)
        .await
    {
        Ok(ran) => return capture_failed("maim", &ran),
        Err(ToolError::UnsupportedResource(_)) => {}
        Err(error) => return Err(error),
    }
    let import = [
        "-window".to_owned(),
        window.unwrap_or("root").to_owned(),
        format!("png:{output}"),
    ];
    match Helper::new("import", import, Capture::Errors).run(deadline, cancel).await {
        Ok(ran) => capture_failed("import", &ran),
        Err(ToolError::UnsupportedResource(_)) => Err(ToolError::UnsupportedResource(
            "Missing helper program to capture the screen: install the maim or imagemagick package."
                .into(),
        )),
        Err(error) => Err(error),
    }
}

fn capture_failed(program: &str, ran: &Ran) -> Result<(), ToolError> {
    if ran.success() {
        Ok(())
    } else {
        Err(ToolError::UnsupportedResource(format!(
            "{program} could not capture the screen ({})",
            ran.reason()
        )))
    }
}

/// Start a desktop entry, optionally with a URL; or a URL in its default application.
pub(crate) async fn open(
    entry: Option<(&str, &Path)>,
    url: Option<&str>,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    let Some((id, path)) = entry else {
        let url = url.unwrap_or_default();
        let ran = Helper::new("xdg-open", [url], Capture::Launch)
            .run(deadline, cancel)
            .await?;
        return launched("xdg-open", &ran);
    };
    let mut args = vec![id.strip_suffix(".desktop").unwrap_or(id).to_owned()];
    args.extend(url.map(str::to_owned));
    match Helper::new("gtk-launch", args, Capture::Launch)
        .run(deadline, cancel)
        .await
    {
        Ok(ran) => return launched("gtk-launch", &ran),
        Err(ToolError::UnsupportedResource(_)) => {}
        Err(error) => return Err(error),
    }
    let mut args = vec!["launch".to_owned(), path.to_string_lossy().into_owned()];
    args.extend(url.map(str::to_owned));
    let ran = Helper::new("gio", args, Capture::Launch)
        .run(deadline, cancel)
        .await
        .map_err(|error| {
            if matches!(error, ToolError::UnsupportedResource(_)) {
                ToolError::UnsupportedResource(
                    "Missing helper program to start applications: install GTK's gtk-launch or GLib's gio."
                        .into(),
                )
            } else {
                error
            }
        })?;
    launched("gio", &ran)
}

fn launched(program: &str, ran: &Ran) -> Result<(), ToolError> {
    if ran.success() {
        Ok(())
    } else {
        Err(ToolError::UnsupportedResource(format!(
            "{program} could not open it"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wm_class_values_are_read_in_order() {
        let values =
            parse_wm_class(r#"WM_CLASS(STRING) = "gnome-terminal-server", "Gnome-terminal""#);
        assert_eq!(values, ["gnome-terminal-server", "Gnome-terminal"]);
        assert_eq!(
            parse_wm_class("WM_CLASS:  not found."),
            Vec::<String>::new()
        );
    }

    #[test]
    fn terminals_are_recognized_exactly_or_by_their_suffix() {
        let names = |values: &[&str]| values.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();
        assert!(is_terminal_class(&names(&[
            "gnome-terminal-server",
            "Gnome-terminal"
        ])));
        assert!(is_terminal_class(&names(&["org.wezfurlong.wezterm"])));
        assert!(is_terminal_class(&names(&["st-256color"])));
        assert!(!is_terminal_class(&names(&["firefox", "Firefox"])));
        assert!(!is_terminal_class(&names(&["steam"])));
    }
}
