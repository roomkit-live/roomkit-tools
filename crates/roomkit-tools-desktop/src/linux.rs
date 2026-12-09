//! Linux desktops through their helper programs: X11 (`xclip`, `xdotool`, `xprop`,
//! `maim` or `import`), wlroots Wayland compositors (`wl-copy`, `wl-paste`,
//! `wtype`, `grim`), and on any of them the sound (`wpctl` or `pactl`) and the
//! media players (`playerctl`).

use std::path::Path;
use std::time::Instant;

use roomkit_tools_core::ToolError;
use tokio_util::sync::CancellationToken;

use crate::helper::{Capture, Helper, Ran, missing_helper};
use crate::local::{Session, Shot};
use crate::{ActiveWindowResult, MediaAction, ScreenCaptureTarget};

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

/// The clipboard, or the selection the person made (the primary selection,
/// which needs no copy).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Board {
    Clipboard,
    Selection,
}

pub(crate) async fn read_clipboard(
    session: Session,
    board: Board,
    max: usize,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Ran, ToolError> {
    let helper = match (session, board) {
        (Session::Wayland, Board::Clipboard) => Helper::new(
            "wl-paste",
            ["--no-newline", "--type", "text"],
            Capture::Output(max),
        ),
        (Session::Wayland, Board::Selection) => Helper::new(
            "wl-paste",
            ["--primary", "--no-newline", "--type", "text"],
            Capture::Output(max),
        ),
        #[cfg(windows)]
        (Session::Windows, _) => return Err(not_here()),
        (Session::X11 | Session::MacOs, board) => Helper::new(
            "xclip",
            [
                "-selection",
                match board {
                    Board::Clipboard => "clipboard",
                    Board::Selection => "primary",
                },
                "-out",
                "-target",
                "UTF8_STRING",
            ],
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
        #[cfg(windows)]
        Session::Windows => return Err(not_here()),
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
        #[cfg(windows)]
        Session::Windows => Err(not_here()),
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

/// Windows reaching the Linux helpers: the desktop routes it to Win32 first.
#[cfg(windows)]
fn not_here() -> ToolError {
    ToolError::UnsupportedResource("The Linux helper programs do not drive Windows.".into())
}

/// Name the X11 window the person works in: its class and title.
pub(crate) async fn focused_window(
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<ActiveWindowResult, ToolError> {
    let Some(window) = person_window(deadline, cancel).await? else {
        return Ok(ActiveWindowResult {
            application: None,
            title: None,
            url: None,
        });
    };
    let classes = window_classes(&window, deadline, cancel).await?;
    let title = window_name(&window, deadline, cancel).await?;
    Ok(ActiveWindowResult {
        application: classes.last().cloned(),
        title,
        url: None,
    })
}

async fn window_name(
    window: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Option<String>, ToolError> {
    let ran = Helper::new("xdotool", ["getwindowname", window], Capture::Output(4096))
        .run(deadline, cancel)
        .await?;
    let title = String::from_utf8_lossy(&ran.stdout).trim().to_owned();
    Ok((ran.success() && !title.is_empty()).then_some(title))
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

/// The window the person works in: the focused one, or, when that one is this
/// application's own (the person clicked it to talk), the highest other
/// window that is shown, as macOS skips the host's windows.
async fn person_window(
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Option<String>, ToolError> {
    let Some(focused) = active_window(deadline, cancel).await? else {
        return Ok(None);
    };
    let own = std::process::id();
    if window_state(&focused, deadline, cancel).await?.pid != Some(own) {
        return Ok(Some(focused));
    }
    let ran = Helper::new(
        "xprop",
        ["-root", "_NET_CLIENT_LIST_STACKING"],
        Capture::Output(64 * 1024),
    )
    .run(deadline, cancel)
    .await?;
    // Bottom to top: the highest comes last.
    for window in parse_window_list(&String::from_utf8_lossy(&ran.stdout))
        .into_iter()
        .rev()
    {
        let state = window_state(&window, deadline, cancel).await?;
        if state.pid != Some(own) && state.person_uses {
            return Ok(Some(window));
        }
    }
    Ok(None)
}

/// What `xprop` tells of a window: its process, and whether it is shown and
/// is not a panel or the desktop.
pub(crate) struct WindowState {
    pid: Option<u32>,
    person_uses: bool,
}

async fn window_state(
    window: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<WindowState, ToolError> {
    let ran = Helper::new(
        "xprop",
        [
            "-id",
            window,
            "_NET_WM_PID",
            "_NET_WM_STATE",
            "_NET_WM_WINDOW_TYPE",
        ],
        Capture::Output(4096),
    )
    .run(deadline, cancel)
    .await?;
    Ok(parse_window_state(&String::from_utf8_lossy(&ran.stdout)))
}

/// `xprop -id W _NET_WM_PID _NET_WM_STATE _NET_WM_WINDOW_TYPE`.
pub(crate) fn parse_window_state(text: &str) -> WindowState {
    let pid = text.lines().find_map(|line| {
        line.strip_prefix("_NET_WM_PID(CARDINAL) =")?
            .trim()
            .parse()
            .ok()
    });
    let hidden = text.contains("_NET_WM_STATE_HIDDEN");
    let furniture = ["_NET_WM_WINDOW_TYPE_DOCK", "_NET_WM_WINDOW_TYPE_DESKTOP"]
        .iter()
        .any(|kind| text.contains(kind));
    WindowState {
        pid,
        person_uses: !hidden && !furniture,
    }
}

/// The windows of `xprop -root _NET_CLIENT_LIST_STACKING`, in decimal as
/// `xdotool` gives them.
pub(crate) fn parse_window_list(text: &str) -> Vec<String> {
    let Some((_, list)) = text.split_once('#') else {
        return Vec::new();
    };
    list.split(',')
        .filter_map(|id| u64::from_str_radix(id.trim().strip_prefix("0x")?, 16).ok())
        .map(|id| id.to_string())
        .collect()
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
        #[cfg(windows)]
        (Session::Windows, _) => Err(not_here()),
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
            let window = person_window(deadline, cancel).await?.ok_or_else(|| {
                ToolError::UnsupportedResource(
                    "No window has the focus; capture target \"screen\" instead.".into(),
                )
            })?;
            let classes = window_classes(&window, deadline, cancel).await?;
            let title = window_name(&window, deadline, cancel).await?;
            x11_grab(Some(&window), &output, deadline, cancel).await?;
            Ok(Shot {
                application: classes.last().cloned(),
                title,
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

/// The default output's volume and mute, through `PipeWire`'s `wpctl` or
/// `PulseAudio`'s `pactl`, after changing them as asked.
pub(crate) async fn audio_volume(
    level: Option<u8>,
    muted: Option<bool>,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(u8, bool), ToolError> {
    match wpctl(level, muted, deadline, cancel).await {
        Err(ToolError::UnsupportedResource(message)) if message == missing_helper("wpctl") => {}
        done => return done,
    }
    match pactl(level, muted, deadline, cancel).await {
        Err(ToolError::UnsupportedResource(message)) if message == missing_helper("pactl") => {
            Err(ToolError::UnsupportedResource(
                "Missing helper program to control the volume: install WirePlumber's wpctl (wireplumber) or PulseAudio's pactl (pulseaudio-utils).".into(),
            ))
        }
        done => done,
    }
}

async fn wpctl(
    level: Option<u8>,
    muted: Option<bool>,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(u8, bool), ToolError> {
    const SINK: &str = "@DEFAULT_AUDIO_SINK@";
    if let Some(level) = level {
        let level = format!("{level}%");
        sound(
            "wpctl",
            ["set-volume", SINK, level.as_str()],
            deadline,
            cancel,
        )
        .await?;
    }
    if let Some(muted) = muted {
        let muted = if muted { "1" } else { "0" };
        sound("wpctl", ["set-mute", SINK, muted], deadline, cancel).await?;
    }
    let read = sound("wpctl", ["get-volume", SINK], deadline, cancel).await?;
    parse_wpctl(&read)
}

async fn pactl(
    level: Option<u8>,
    muted: Option<bool>,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(u8, bool), ToolError> {
    const SINK: &str = "@DEFAULT_SINK@";
    if let Some(level) = level {
        let level = format!("{level}%");
        sound(
            "pactl",
            ["set-sink-volume", SINK, level.as_str()],
            deadline,
            cancel,
        )
        .await?;
    }
    if let Some(muted) = muted {
        let muted = if muted { "1" } else { "0" };
        sound("pactl", ["set-sink-mute", SINK, muted], deadline, cancel).await?;
    }
    let volume = sound("pactl", ["get-sink-volume", SINK], deadline, cancel).await?;
    let mute = sound("pactl", ["get-sink-mute", SINK], deadline, cancel).await?;
    parse_pactl(&volume, &mute)
}

/// Run a sound helper and return its output, or its refusal. It runs in the C
/// locale: `pactl` translates "yes" and "no".
async fn sound<const N: usize>(
    program: &'static str,
    args: [&str; N],
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<String, ToolError> {
    let ran = Helper::new(program, args, Capture::Output(4096))
        .env("LC_ALL", "C")
        .run(deadline, cancel)
        .await?;
    if ran.success() {
        Ok(String::from_utf8_lossy(&ran.stdout).into_owned())
    } else {
        Err(ToolError::UnsupportedResource(format!(
            "{program} could not reach the sound server ({})",
            ran.reason()
        )))
    }
}

/// `wpctl get-volume`: "Volume: 0.45", with " [MUTED]" when muted.
pub(crate) fn parse_wpctl(text: &str) -> Result<(u8, bool), ToolError> {
    let fraction = text
        .split_whitespace()
        .nth(1)
        .and_then(|word| word.parse::<f64>().ok())
        .filter(|fraction| fraction.is_finite() && *fraction >= 0.0)
        .ok_or_else(|| unreadable_volume("wpctl"))?;
    Ok((percent(fraction * 100.0), text.contains("[MUTED]")))
}

/// `pactl get-sink-volume` ("... /  45% / ...") and `get-sink-mute` ("Mute: yes").
pub(crate) fn parse_pactl(volume: &str, mute: &str) -> Result<(u8, bool), ToolError> {
    let level = volume
        .split_whitespace()
        .find_map(|word| word.strip_suffix('%')?.parse::<f64>().ok())
        .ok_or_else(|| unreadable_volume("pactl"))?;
    Ok((percent(level), mute.trim().ends_with("yes")))
}

/// A volume in percent, rounded and capped at 100: a boosted output reads 100.
pub(crate) fn percent(value: f64) -> u8 {
    let mut level = 0_u8;
    while level < 100 && f64::from(level) + 0.5 <= value {
        level += 1;
    }
    level
}

fn unreadable_volume(program: &str) -> ToolError {
    ToolError::UnsupportedResource(format!("{program} returned an unreadable volume"))
}

/// Press a media key for the player in use, through `playerctl`.
pub(crate) async fn control_media(
    action: MediaAction,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    let command = match action {
        MediaAction::PlayPause => "play-pause",
        MediaAction::Next => "next",
        MediaAction::Previous => "previous",
    };
    let ran = Helper::new("playerctl", [command], Capture::Errors)
        .run(deadline, cancel)
        .await?;
    if ran.success() {
        return Ok(());
    }
    let reason = ran.reason();
    Err(ToolError::UnsupportedResource(
        if reason.to_lowercase().contains("no players found") {
            "No media player is running.".to_owned()
        } else {
            format!("playerctl could not reach the media player ({reason})")
        },
    ))
}

/// Show a notification through the desktop's notification service.
pub(crate) async fn notify(
    title: &str,
    message: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    let ran = Helper::new(
        "notify-send",
        ["--urgency=critical", "--", title, message],
        Capture::Errors,
    )
    .run(deadline, cancel)
    .await?;
    if ran.success() {
        Ok(())
    } else {
        Err(ToolError::UnsupportedResource(format!(
            "notify-send could not show the notification ({})",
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

    #[test]
    fn windows_read_from_xprop() {
        let list = "_NET_CLIENT_LIST_STACKING(WINDOW): window id # 0x1a00003, 0x2c00007";
        assert_eq!(parse_window_list(list), ["27262979", "46137351"]);
        assert_eq!(
            parse_window_list("_NET_CLIENT_LIST_STACKING:  not found."),
            Vec::<String>::new()
        );
        let notes = parse_window_state(
            "_NET_WM_PID(CARDINAL) = 4242\n_NET_WM_STATE(ATOM) = _NET_WM_STATE_FOCUSED\n\
             _NET_WM_WINDOW_TYPE(ATOM) = _NET_WM_WINDOW_TYPE_NORMAL",
        );
        assert_eq!(notes.pid, Some(4242));
        assert!(notes.person_uses);
        let minimized = parse_window_state("_NET_WM_STATE(ATOM) = _NET_WM_STATE_HIDDEN");
        assert_eq!(minimized.pid, None);
        assert!(!minimized.person_uses);
        assert!(
            !parse_window_state("_NET_WM_WINDOW_TYPE(ATOM) = _NET_WM_WINDOW_TYPE_DOCK").person_uses
        );
    }

    #[test]
    fn the_volume_reads_from_wpctl_and_pactl() {
        assert_eq!(parse_wpctl("Volume: 0.45\n").unwrap(), (45, false));
        assert_eq!(parse_wpctl("Volume: 0.30 [MUTED]\n").unwrap(), (30, true));
        assert_eq!(parse_wpctl("Volume: 1.50\n").unwrap(), (100, false));
        assert!(parse_wpctl("Volume: nan").is_err());
        assert_eq!(
            parse_pactl(
                "Volume: front-left: 29491 /  45% / -20.81 dB,   front-right: 29491 /  45% / -20.81 dB\n        balance 0.00\n",
                "Mute: no\n"
            )
            .unwrap(),
            (45, false)
        );
        assert_eq!(
            parse_pactl("Volume: mono: 0 /   0% / -inf dB", "Mute: yes").unwrap(),
            (0, true)
        );
        assert!(parse_pactl("Volume:", "Mute: no").is_err());
    }
}
