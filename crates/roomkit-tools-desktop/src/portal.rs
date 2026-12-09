//! The desktop portals GNOME and KDE Plasma offer under Wayland, over the
//! session D-Bus: `RemoteDesktop` presses the paste keys, `Screenshot` copies
//! the screen. Their compositors let applications do neither otherwise.
//!
//! The desktop asks the person once before keys are pressed ("remote
//! interaction"); the restore token each session returns skips the question
//! next time. A token serves once, so the newest is kept, readable by its
//! owner only. Each paste opens a session, presses the keys and closes it: a
//! session left open would keep the desktop's remote-control indicator on.

use std::collections::HashMap;
use std::future::{Future, poll_fn};
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::{Duration, Instant};

use futures_core::Stream;
use roomkit_tools_core::ToolError;
use tokio_util::sync::CancellationToken;
use zbus::message::Type;
use zbus::{Connection, DynamicType, MatchRule, MessageStream, ObjectPath, OwnedVariant, Variant};

use crate::local::blocking;

const BUS: &str = "org.freedesktop.portal.Desktop";
const PORTAL: &str = "/org/freedesktop/portal/desktop";
const REMOTE_DESKTOP: &str = "org.freedesktop.portal.RemoteDesktop";
const SCREENSHOT: &str = "org.freedesktop.portal.Screenshot";
/// `AvailableDeviceTypes` and `SelectDevices` bit.
const KEYBOARD: u32 = 1;
const PERSIST_UNTIL_REVOKED: u32 = 2;
/// How long the person has to answer the desktop's question.
pub(crate) const ANSWER_WITHIN: Duration = Duration::from_secs(60);
/// X keysyms: the portal maps them through the active layout, AZERTY included.
const CONTROL_L: i32 = 0xffe3;
const LETTER_V: i32 = 0x76;

type Results = HashMap<String, OwnedVariant>;

/// How long a request may take: the portal's reply by the tool's deadline,
/// or the person's answer to the desktop's question, which gets a minute.
#[derive(Clone, Copy)]
enum Wait {
    Reply(Instant),
    Answer(Instant),
}

/// Press Ctrl+V through the `RemoteDesktop` portal, the session's calls bounded
/// by `deadline` and the person's answer by [`ANSWER_WITHIN`]. Nothing is
/// pressed when `cancel` fires before the desktop answers: the focus may have
/// moved since.
pub(crate) async fn press_paste(
    desktop: &str,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    let portal = Portal::connect(desktop, "paste", deadline, cancel).await?;
    portal.require_keyboard(deadline, cancel).await?;
    let session = portal.create_session(deadline, cancel).await?;
    let pressed = portal.press(&session, deadline, cancel).await;
    portal.close(&session).await;
    pressed
}

/// Copy the whole screen into `file` through the `Screenshot` portal. The
/// file the portal wrote is removed once read: it was made for this capture.
pub(crate) async fn capture_screen(
    desktop: &str,
    file: &Path,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), ToolError> {
    let portal = Portal::connect(desktop, "capture the screen", deadline, cancel).await?;
    let token = handle_token();
    let options = HashMap::from([
        ("handle_token", Variant::from(token.as_str())),
        ("interactive", Variant::from(false)),
    ]);
    let results = portal
        .request(
            SCREENSHOT,
            "Screenshot",
            &("", options),
            &token,
            Wait::Answer(deadline),
            cancel,
        )
        .await?;
    let uri = text(&results, "uri").ok_or_else(|| {
        ToolError::UnsupportedResource("The desktop's screenshot portal gave no image.".into())
    })?;
    let written = url::Url::parse(&uri)
        .ok()
        .and_then(|uri| uri.to_file_path().ok())
        .ok_or_else(|| {
            ToolError::UnsupportedResource(format!(
                "The desktop's screenshot portal gave an image this application cannot read ({uri})."
            ))
        })?;
    let file = file.to_owned();
    blocking(move || {
        let copied = std::fs::copy(&written, &file).map(|_| ());
        // Removed whether or not it was read: nobody else asked for it.
        drop(std::fs::remove_file(&written));
        copied
    })
    .await?
    .map_err(|source| ToolError::Io {
        operation: "read the desktop's screenshot",
        source,
    })
}

struct Portal {
    connection: Connection,
    desktop: String,
}

impl Portal {
    async fn connect(
        desktop: &str,
        doing: &str,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<Self, ToolError> {
        let connection = bounded(
            async {
                Connection::session().await.map_err(|error| {
                    ToolError::UnsupportedResource(format!(
                        "To {doing} on {desktop} under Wayland, this application needs the session bus, and it cannot reach it ({error})."
                    ))
                })
            },
            deadline,
            cancel,
        )
        .await?;
        Ok(Self {
            connection,
            desktop: desktop.to_owned(),
        })
    }

    /// Refuse a desktop whose portal has no keyboard to offer: none at all,
    /// or one without remote interaction.
    async fn require_keyboard(
        &self,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<(), ToolError> {
        let reply = bounded(
            async {
                self.connection
                    .call_method(
                        Some(BUS),
                        PORTAL,
                        Some("org.freedesktop.DBus.Properties"),
                        "Get",
                        &(REMOTE_DESKTOP, "AvailableDeviceTypes"),
                    )
                    .await
                    .map_err(|error| self.missing(&error))
            },
            deadline,
            cancel,
        )
        .await?;
        let types = reply
            .body()
            .deserialize::<OwnedVariant>()
            .ok()
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or_default();
        if types & KEYBOARD == 0 {
            return Err(ToolError::UnsupportedResource(format!(
                "The remote interaction portal of {} offers no keyboard: clipboard_paste cannot press keys there. clipboard_write puts the text on the clipboard for the person to paste.",
                self.desktop
            )));
        }
        Ok(())
    }

    /// Open a remote interaction session with the keyboard, the person
    /// allowing it once.
    async fn create_session(
        &self,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<String, ToolError> {
        let token = handle_token();
        let session_token = handle_token();
        let options = HashMap::from([
            ("handle_token", Variant::from(token.as_str())),
            (
                "session_handle_token",
                Variant::from(session_token.as_str()),
            ),
        ]);
        let created = self
            .request(
                REMOTE_DESKTOP,
                "CreateSession",
                &(options,),
                &token,
                Wait::Reply(deadline),
                cancel,
            )
            .await?;
        let session = text(&created, "session_handle").ok_or_else(|| {
            ToolError::UnsupportedResource(
                "The remote interaction portal opened no session.".into(),
            )
        })?;
        let started = self.start(&session, deadline, cancel).await;
        if started.is_err() {
            self.close(&session).await;
        }
        started.map(|()| session)
    }

    async fn start(
        &self,
        session: &str,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<(), ToolError> {
        let path = object_path(session)?;
        let token = handle_token();
        let restore = blocking(read_restore_token).await?;
        let mut options = HashMap::from([
            ("handle_token", Variant::from(token.as_str())),
            ("types", Variant::from(KEYBOARD)),
            ("persist_mode", Variant::from(PERSIST_UNTIL_REVOKED)),
        ]);
        if let Some(restore) = &restore {
            options.insert("restore_token", Variant::from(restore.as_str()));
        }
        self.request(
            REMOTE_DESKTOP,
            "SelectDevices",
            &(&path, options),
            &token,
            Wait::Reply(deadline),
            cancel,
        )
        .await?;
        let token = handle_token();
        let options = HashMap::from([("handle_token", Variant::from(token.as_str()))]);
        // The person answers the desktop's question, the first time.
        let started = self
            .request(
                REMOTE_DESKTOP,
                "Start",
                &(&path, "", options),
                &token,
                Wait::Answer(deadline),
                cancel,
            )
            .await?;
        let devices = started
            .get("devices")
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or_default();
        if let Some(restore) = text(&started, "restore_token") {
            blocking(move || save_restore_token(&restore)).await?;
        }
        if devices & KEYBOARD == 0 {
            return Err(ToolError::AccessRefused(
                "The desktop allowed remote interaction without the keyboard: clipboard_paste cannot press keys. clipboard_write puts the text on the clipboard for the person to paste.".into(),
            ));
        }
        Ok(())
    }

    /// Press Ctrl and V, then release in reverse every key the portal took, so
    /// a failure halfway leaves no modifier held.
    async fn press(
        &self,
        session: &str,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<(), ToolError> {
        if cancel.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        let path = object_path(session)?;
        let mut pressed = Vec::new();
        let mut outcome = Ok(());
        for keysym in [CONTROL_L, LETTER_V] {
            match self.key(&path, keysym, true, deadline).await {
                Ok(()) => pressed.push(keysym),
                Err(error) => {
                    outcome = Err(error);
                    break;
                }
            }
        }
        // Released even past the deadline: a held Ctrl would be worse.
        let release_by = Instant::now() + Duration::from_secs(2);
        for keysym in pressed.into_iter().rev() {
            drop(self.key(&path, keysym, false, release_by).await);
        }
        outcome
    }

    async fn key(
        &self,
        session: &ObjectPath<'_>,
        keysym: i32,
        down: bool,
        deadline: Instant,
    ) -> Result<(), ToolError> {
        let options: HashMap<&str, Variant<'_>> = HashMap::new();
        bounded(
            async {
                self.connection
                    .call_method(
                        Some(BUS),
                        PORTAL,
                        Some(REMOTE_DESKTOP),
                        "NotifyKeyboardKeysym",
                        &(session, options, keysym, u32::from(down)),
                    )
                    .await
                    .map(|_| ())
                    .map_err(|error| {
                        ToolError::AccessRefused(format!(
                            "The desktop refused the paste keystroke ({}).",
                            error_name(&error)
                        ))
                    })
            },
            deadline,
            &CancellationToken::new(),
        )
        .await
    }

    async fn close(&self, session: &str) {
        self.close_object(session, "org.freedesktop.portal.Session")
            .await;
    }

    /// Close a portal session or request, at best: nothing is left to do
    /// when it fails.
    async fn close_object(&self, object: &str, interface: &str) {
        let Ok(path) = object_path(object) else {
            return;
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        drop(
            bounded(
                async {
                    self.connection
                        .call_method(Some(BUS), &path, Some(interface), "Close", &())
                        .await
                        .map(|_| ())
                        .map_err(|error| self.missing(&error))
                },
                deadline,
                &CancellationToken::new(),
            )
            .await,
        );
    }

    /// Call a portal method and wait for its request's `Response`, whose
    /// codes are 0 granted, 1 declined by the person, 2 anything else. The
    /// response is listened for before the call: it may come before the
    /// call's own reply. A request given up is closed, which takes the
    /// desktop's question off the screen.
    async fn request<B>(
        &self,
        interface: &str,
        method: &str,
        body: &B,
        token: &str,
        wait: Wait,
        cancel: &CancellationToken,
    ) -> Result<Results, ToolError>
    where
        B: serde::Serialize + DynamicType,
    {
        let sender = self
            .connection
            .unique_name()
            .map(|name| name.trim_start_matches(':').replace('.', "_"))
            .unwrap_or_default();
        let request = format!("{PORTAL}/request/{sender}/{token}");
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface("org.freedesktop.portal.Request")
            .member("Response")
            .path(request.as_str())
            .build()
            .map_err(|error| self.missing(&error))?;
        let until = match wait {
            Wait::Reply(deadline) => deadline,
            Wait::Answer(deadline) => deadline.max(Instant::now() + ANSWER_WITHIN),
        };
        let outcome = bounded(
            async {
                let mut responses = MessageStream::for_match_rule(rule, &self.connection, None)
                    .await
                    .map_err(|error| self.missing(&error))?;
                self.connection
                    .call_method(Some(BUS), PORTAL, Some(interface), method, body)
                    .await
                    .map_err(|error| self.missing(&error))?;
                let response = poll_fn(|context| Pin::new(&mut responses).poll_next(context))
                    .await
                    .ok_or_else(|| self.failed(method))?
                    .map_err(|error| self.missing(&error))?;
                let (code, results) = response
                    .body()
                    .deserialize::<(u32, Results)>()
                    .map_err(|_| self.failed(method))?;
                match code {
                    0 => Ok(results),
                    1 => Err(self.declined(interface)),
                    _ => Err(self.failed(method)),
                }
            },
            until,
            cancel,
        )
        .await;
        match outcome {
            Err(error @ (ToolError::LimitExceeded(_) | ToolError::Cancelled)) => {
                self.close_object(&request, "org.freedesktop.portal.Request")
                    .await;
                Err(match (error, wait) {
                    (ToolError::LimitExceeded(_), Wait::Answer(_)) => {
                        ToolError::LimitExceeded(format!(
                            "{} asked the person to allow {}, and no answer came within a minute.",
                            self.desktop,
                            if interface == SCREENSHOT {
                                "the screen capture"
                            } else {
                                "remote interaction to paste"
                            }
                        ))
                    }
                    (error, _) => error,
                })
            }
            done => done,
        }
    }

    /// A portal that is not there, or a bus error.
    fn missing(&self, error: &zbus::Error) -> ToolError {
        let name = error_name(error);
        if name.starts_with("org.freedesktop.DBus.Error.ServiceUnknown")
            || name.starts_with("org.freedesktop.DBus.Error.UnknownInterface")
            || name.starts_with("org.freedesktop.DBus.Error.UnknownMethod")
            || name.starts_with("org.freedesktop.DBus.Error.UnknownObject")
        {
            let package = if self.desktop == "GNOME" {
                "xdg-desktop-portal-gnome"
            } else {
                "xdg-desktop-portal-kde"
            };
            ToolError::UnsupportedResource(format!(
                "{} has no desktop portal for this here: install {package}.",
                self.desktop
            ))
        } else {
            ToolError::UnsupportedResource(format!("The desktop portal failed ({name})."))
        }
    }

    fn declined(&self, interface: &str) -> ToolError {
        if interface == SCREENSHOT {
            ToolError::AccessRefused(format!(
                "Capturing the screen needs the permission of {}, and it was declined.",
                self.desktop
            ))
        } else {
            ToolError::AccessRefused(format!(
                "Pasting needs the permission of {} for remote interaction, and it was declined. clipboard_write puts the text on the clipboard for the person to paste.",
                self.desktop
            ))
        }
    }

    fn failed(&self, method: &str) -> ToolError {
        ToolError::UnsupportedResource(format!(
            "The desktop portal of {} refused {method}.",
            self.desktop
        ))
    }
}

/// Run `work` until `deadline`, or until `cancel` fires.
async fn bounded<T>(
    work: impl Future<Output = Result<T, ToolError>>,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<T, ToolError> {
    tokio::select! {
        () = cancel.cancelled() => Err(ToolError::Cancelled),
        () = tokio::time::sleep_until(deadline.into()) => Err(ToolError::LimitExceeded(
            "The desktop portal did not answer before the deadline".into(),
        )),
        done = work => done,
    }
}

fn object_path(session: &str) -> Result<ObjectPath<'_>, ToolError> {
    ObjectPath::try_from(session).map_err(|_| {
        ToolError::UnsupportedResource(format!(
            "The remote interaction portal gave an invalid session ({session})."
        ))
    })
}

fn text(results: &Results, key: &str) -> Option<String> {
    let value = results.get(key)?;
    <&str>::try_from(&**value)
        .map(str::to_owned)
        .ok()
        .or_else(|| {
            ObjectPath::try_from(&**value)
                .ok()
                .map(|path| path.as_str().to_owned())
        })
        .filter(|text| !text.is_empty())
}

fn error_name(error: &zbus::Error) -> String {
    if let zbus::Error::MethodError(name, detail, _) = error {
        match detail {
            Some(detail) => format!("{}: {detail}", name.as_str()),
            None => name.as_str().to_owned(),
        }
    } else {
        error.to_string()
    }
}

/// A token naming one request or session, unique enough within this
/// connection.
fn handle_token() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "roomkit_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Where the restore token is kept: `$XDG_STATE_HOME/roomkit-tools`, or
/// `~/.local/state/roomkit-tools`.
fn restore_token_file() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .filter(|path| Path::new(path).is_absolute())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|path| Path::new(path).is_absolute())
                .map(|home| Path::new(&home).join(".local/state"))
        })?;
    Some(state.join("roomkit-tools").join("remote-desktop-token"))
}

fn read_restore_token() -> Option<String> {
    let token = std::fs::read_to_string(restore_token_file()?).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

/// Keep the newest restore token, readable by its owner only: it lets this
/// application press keys without asking again. A failure only means the
/// desktop asks again.
fn save_restore_token(token: &str) {
    let Some(file) = restore_token_file() else {
        return;
    };
    let saved = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| {
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&file)?;
            // Also a file an older copy left wider.
            out.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            out.write_all(token.as_bytes())
        });
    drop(saved);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_unique_and_valid_object_path_elements() {
        let (one, two) = (handle_token(), handle_token());
        assert_ne!(one, two);
        assert!(
            one.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        );
    }

    #[test]
    fn results_read_strings_and_paths() {
        let results = Results::from([
            (
                "uri".to_owned(),
                OwnedVariant::try_from(Variant::from("file:///tmp/a.png")).unwrap(),
            ),
            (
                "session_handle".to_owned(),
                OwnedVariant::try_from(Variant::from(
                    ObjectPath::try_from("/org/freedesktop/portal/desktop/session/1_2/t").unwrap(),
                ))
                .unwrap(),
            ),
            (
                "empty".to_owned(),
                OwnedVariant::try_from(Variant::from("")).unwrap(),
            ),
        ]);
        assert_eq!(text(&results, "uri").as_deref(), Some("file:///tmp/a.png"));
        assert_eq!(
            text(&results, "session_handle").as_deref(),
            Some("/org/freedesktop/portal/desktop/session/1_2/t")
        );
        assert_eq!(text(&results, "empty"), None);
        assert_eq!(text(&results, "missing"), None);
    }
}
