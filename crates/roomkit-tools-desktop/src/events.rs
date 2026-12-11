//! Opt-in, allowlisted context changes from the foreground desktop.

use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use futures_util::stream::{self, BoxStream, Stream, StreamExt};
use roomkit_tools_core::ToolError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::helper::{Capture, Helper};

const TERMINALS: &[&str] = &[
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "com.mitchellh.ghostty",
    "org.alacritty",
    "net.kovidgoyal.kitty",
];
const BROWSERS: &[&str] = &[
    "com.google.Chrome",
    "com.microsoft.edgemac",
    "com.brave.Browser",
    "org.chromium.Chromium",
];

/// The observation that changed the context.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DesktopContextKind {
    /// Initial approved application, change of foreground window, or loss of shared context.
    ForegroundChanged,
    /// The approved domain changed inside the same window.
    DomainChanged,
    /// Recent keyboard activity in a shared terminal or while a shared browser domain was visible.
    KeyboardActivity,
}

/// A coarse observation. All names come from the host's allowlists.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct DesktopContextEvent {
    /// Kind of context change.
    pub kind: DesktopContextKind,
    /// Approved application bundle identifier, or None when context was cleared.
    pub application: Option<String>,
    /// Exact approved HTTP(S) hostname when available.
    pub domain: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Window {
    System(u32),
    Browser { browser: u32 },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    application: String,
    window: Option<Window>,
    domain: Option<String>,
    recent: bool,
}

#[derive(Default)]
struct ContextChanges {
    previous: Option<Sample>,
    // A global recency signal cannot identify which window received a key.
    // Count only activity after this shared focus was first confirmed.
    focused_since: Option<Instant>,
}

impl ContextChanges {
    fn lookback(&self, now: Instant) -> Duration {
        self.focused_since
            .map_or(Duration::ZERO, |since| now.duration_since(since))
            .min(Duration::from_secs(2))
    }

    fn update(&mut self, sample: Option<Sample>, now: Instant) -> Option<DesktopContextEvent> {
        let mut sample = sample;
        let same_window = self
            .previous
            .as_ref()
            .zip(sample.as_ref())
            .is_some_and(|(a, b)| a.application == b.application && a.window == b.window);
        if !same_window
            || self.previous.as_ref().and_then(|s| s.domain.as_ref())
                != sample.as_ref().and_then(|s| s.domain.as_ref())
        {
            self.focused_since = sample.as_ref().map(|_| now);
            // The helper used the previous context's lookback. Start the new one clean.
            if let Some(s) = &mut sample {
                s.recent = false;
            }
        }
        let kind = match (&self.previous, &sample) {
            (None, None) => None,
            _ if !same_window => Some(DesktopContextKind::ForegroundChanged),
            (Some(old), Some(new)) if new.domain != old.domain => {
                Some(DesktopContextKind::DomainChanged)
            }
            (Some(old), Some(new)) if new.recent && !old.recent => {
                Some(DesktopContextKind::KeyboardActivity)
            }
            _ => None,
        };
        self.previous = sample;
        kind.map(|kind| DesktopContextEvent {
            kind,
            application: self.previous.as_ref().map(|s| s.application.clone()),
            domain: self.previous.as_ref().and_then(|s| s.domain.clone()),
        })
    }
}

fn valid_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && bytes
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'-')
}

struct Policy {
    applications: Vec<String>,
    domains: Vec<String>,
    arguments: String,
    keyboard_terminals: &'static [&'static str],
    browser_keyboard_activity: bool,
    retry_domains_at: Option<Instant>,
}

impl Policy {
    fn new(
        applications: Vec<String>,
        domains: Option<Vec<String>>,
        keyboard_activity: Option<bool>,
        browser_keyboard_activity: bool,
    ) -> Result<Self, ToolError> {
        let domains = domains.unwrap_or_default();
        if browser_keyboard_activity && domains.is_empty() {
            return Err(ToolError::InvalidInput(
                "browser keyboard activity requires at least one approved domain".into(),
            ));
        }
        if applications.is_empty()
            || applications.len() > 64
            || domains.len() > 64
            || applications
                .iter()
                .chain(&domains)
                .any(|v| v.len() > 253 || !v.split('.').all(valid_label))
        {
            return Err(ToolError::InvalidInput(
                "provide 1 to 64 application bundle IDs and up to 64 exact DNS hostnames".into(),
            ));
        }
        let domains: Vec<_> = domains
            .into_iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        let keyboard_terminals = if keyboard_activity.unwrap_or(false) {
            TERMINALS
        } else {
            &[]
        };
        let arguments = serde_json::to_string(&(
            &applications,
            &domains,
            keyboard_terminals,
            BROWSERS,
            browser_keyboard_activity,
        ))
        .map_err(|_| invalid_sample())?;
        Ok(Self {
            applications,
            domains,
            arguments,
            keyboard_terminals,
            browser_keyboard_activity,
            retry_domains_at: None,
        })
    }

    fn decode(&self, body: &[u8]) -> Result<Option<Sample>, ToolError> {
        let sample: Option<Sample> = serde_json::from_slice(body).map_err(|_| invalid_sample())?;
        if sample.as_ref().is_some_and(|s| {
            let app = s.application.as_str();
            let terminal = self.keyboard_terminals.contains(&app);
            !self.applications.contains(&s.application)
                || s.domain
                    .as_ref()
                    .is_some_and(|d| !BROWSERS.contains(&app) || !self.domains.contains(d))
                || (s.recent
                    && (s.window.is_none()
                        || !(terminal || (self.browser_keyboard_activity && s.domain.is_some()))))
        }) {
            return Err(invalid_sample());
        }
        Ok(sample)
    }

    async fn sample(&mut self, lookback: Duration) -> Result<Option<Sample>, ToolError> {
        if self.domains.is_empty() || self.retry_domains_at.is_some_and(|t| t > Instant::now()) {
            return self.read("application", lookback).await;
        }
        match self.read("domain", lookback).await {
            Err(ToolError::LimitExceeded(_)) => {
                // An unanswered browser Automation request must not end foreground updates.
                self.retry_domains_at = Some(Instant::now() + Duration::from_secs(60));
                self.read("application", lookback).await
            }
            result => result,
        }
    }

    async fn read(&self, mode: &str, lookback: Duration) -> Result<Option<Sample>, ToolError> {
        let ran = Helper::new(
            "/usr/bin/osascript",
            [
                "-l",
                "JavaScript",
                "-e",
                include_str!("context.js"),
                &self.arguments,
                mode,
                &lookback.as_secs_f64().to_string(),
            ],
            Capture::Output(1024),
        )
        .run(
            Instant::now() + Duration::from_secs(4),
            &CancellationToken::new(),
        )
        .await?;
        if !ran.success() || ran.stdout_truncated {
            return Err(invalid_sample());
        }
        self.decode(&ran.stdout)
    }
}

fn invalid_sample() -> ToolError {
    ToolError::Io {
        operation: "read desktop context",
        source: std::io::Error::other("invalid or unavailable foreground sample"),
    }
}

/// A pull-driven stream of context changes for one host-selected session.
/// Constructing it performs no observation. Only macOS currently supplies samples.
pub struct DesktopContextSource {
    events: Option<BoxStream<'static, Result<DesktopContextEvent, ToolError>>>,
}

impl fmt::Debug for DesktopContextSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DesktopContextSource")
            .finish_non_exhaustive()
    }
}

impl DesktopContextSource {
    /// Share only the given bundle IDs. Exact browser domains and coarse
    /// activity in supported terminals are separately opt-in. Samples at
    /// most once per second while a consumer awaits the next change.
    ///
    /// # Errors
    /// Refuses an unsupported platform or malformed or oversized allowlists.
    pub fn new(
        applications: Vec<String>,
        domains: Option<Vec<String>>,
        keyboard_activity: Option<bool>,
    ) -> Result<Self, ToolError> {
        Self::open(applications, domains, keyboard_activity, false)
    }

    /// Also report keyboard activity while a listed domain is visible in a supported browser.
    /// `keyboard_activity` independently enables coarse activity in selected terminals.
    ///
    /// # Errors
    /// Requires a nonempty list of exact domains and the same platform and allowlists as [`Self::new`].
    pub fn with_browser_keyboard_activity(
        applications: Vec<String>,
        domains: Vec<String>,
        keyboard_activity: Option<bool>,
    ) -> Result<Self, ToolError> {
        Self::open(applications, Some(domains), keyboard_activity, true)
    }

    fn open(
        applications: Vec<String>,
        domains: Option<Vec<String>>,
        keyboard_activity: Option<bool>,
        browser_keyboard_activity: bool,
    ) -> Result<Self, ToolError> {
        if !cfg!(target_os = "macos") {
            return Err(ToolError::UnsupportedResource(
                "desktop context requires macOS".into(),
            ));
        }
        let policy = Policy::new(
            applications,
            domains,
            keyboard_activity,
            browser_keyboard_activity,
        )?;
        let events = stream::try_unfold(
            (policy, ContextChanges::default(), true),
            |(mut policy, mut changes, mut first)| async move {
                loop {
                    if !first {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    first = false;
                    let sample = policy.sample(changes.lookback(Instant::now())).await?;
                    if let Some(event) = changes.update(sample, Instant::now()) {
                        return Ok(Some((event, (policy, changes, false))));
                    }
                }
            },
        );
        Ok(Self {
            events: Some(events.boxed()),
        })
    }

    /// Stop sampling and release any in-flight system helper.
    pub fn close(&mut self) {
        self.events = None;
    }
}

impl Stream for DesktopContextSource {
    type Item = Result<DesktopContextEvent, ToolError>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.events
            .as_mut()
            .map_or(Poll::Ready(None), |s| s.as_mut().poll_next(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(app: &str, window: u32, domain: Option<&str>, recent: bool) -> Sample {
        Sample {
            application: app.into(),
            window: Some(Window::System(window)),
            domain: domain.map(String::from),
            recent,
        }
    }

    #[test]
    fn coalesces_activity_and_clears_unshared_context_once() {
        let mut c = ContextChanges::default();
        let now = Instant::now();
        let terminal = || Some(sample("com.apple.Terminal", 41, None, true));
        assert!(c.update(None, now).is_none());
        assert_eq!(
            c.update(terminal(), now).unwrap().kind,
            DesktopContextKind::ForegroundChanged
        );
        assert_eq!(
            c.update(terminal(), now + Duration::from_secs(1))
                .unwrap()
                .kind,
            DesktopContextKind::KeyboardActivity
        );
        assert!(c.update(terminal(), now + Duration::from_secs(4)).is_none());
        let chrome = |domain| Some(sample("com.google.Chrome", 75, domain, false));
        assert_eq!(
            c.update(chrome(None), now + Duration::from_secs(5))
                .unwrap()
                .kind,
            DesktopContextKind::ForegroundChanged
        );
        assert_eq!(
            c.update(chrome(Some("google.com")), now + Duration::from_secs(6))
                .unwrap()
                .kind,
            DesktopContextKind::DomainChanged
        );
        let cleared = c.update(None, now + Duration::from_secs(7)).unwrap();
        assert!(cleared.domain.is_none() && cleared.application.is_none());
        assert!(c.update(None, now + Duration::from_secs(8)).is_none());
    }

    #[test]
    fn rejects_unapproved_values_and_extra_fields_at_the_wire_boundary() {
        let policy = Policy::new(
            vec!["com.google.Chrome".into()],
            Some(vec!["Google.com".into()]),
            None,
            false,
        )
        .unwrap();
        for json in [
            r#"{"application":"com.google.Chrome","domain":"google.com/path?q=secret","recent":false}"#,
            r#"{"application":"com.other","recent":false}"#,
            r#"{"application":"com.google.Chrome","title":"secret","recent":false}"#,
        ] {
            let err = policy.decode(json.as_bytes()).unwrap_err().to_string();
            assert!(!err.contains("secret"));
        }
        assert!(
            policy
                .decode(
                    br#"{"application":"com.google.Chrome","domain":"google.com","recent":false}"#
                )
                .is_ok()
        );
    }

    #[test]
    fn each_browser_domain_starts_its_own_keyboard_baseline() {
        use DesktopContextKind::{DomainChanged, ForegroundChanged, KeyboardActivity};
        let mut changes = ContextChanges::default();
        let now = Instant::now();
        let mut observe = |second, domain, recent| {
            let sample = sample("com.google.Chrome", 75, domain, recent);
            changes
                .update(Some(sample), now + Duration::from_secs(second))
                .map(|e| e.kind)
        };
        assert_eq!(observe(0, None, false), Some(ForegroundChanged));
        assert_eq!(observe(3, Some("google.com"), true), Some(DomainChanged));
        assert_eq!(observe(4, Some("google.com"), true), Some(KeyboardActivity));
        assert_eq!(observe(5, Some("google.com"), true), None);
        assert_eq!(observe(6, Some("google.com"), true), None);
        assert_eq!(
            observe(7, Some("www.google.com"), true),
            Some(DomainChanged)
        );
        assert_eq!(
            observe(8, Some("www.google.com"), true),
            Some(KeyboardActivity)
        );
        assert_eq!(observe(9, Some("www.google.com"), false), None);
        assert_eq!(
            observe(10, Some("www.google.com"), true),
            Some(KeyboardActivity)
        );
        assert_eq!(observe(11, None, false), Some(DomainChanged));
    }

    #[test]
    fn a_brief_key_after_google_gains_focus_survives_the_first_poll() {
        use DesktopContextKind::{DomainChanged, ForegroundChanged, KeyboardActivity};
        let mut changes = ContextChanges::default();
        let start = Instant::now();
        let mut observe = |ms, domain, key_ms| {
            let now = start + Duration::from_millis(ms);
            let recent = Duration::from_millis(ms - key_ms) < changes.lookback(now);
            changes
                .update(Some(sample("com.google.Chrome", 75, domain, recent)), now)
                .map(|e| e.kind)
        };
        assert_eq!(observe(100, None, 0), Some(ForegroundChanged));
        assert_eq!(
            observe(1200, Some("www.google.com"), 1000),
            Some(DomainChanged)
        );
        assert_eq!(observe(1750, Some("www.google.com"), 1000), None);
        assert_eq!(
            observe(2200, Some("www.google.com"), 1800),
            Some(KeyboardActivity)
        );
        assert_eq!(observe(2550, Some("www.google.com"), 1800), None);
    }

    #[test]
    fn browser_and_terminal_activity_need_their_own_permission() {
        let chrome = "com.google.Chrome";
        let terminal = "com.googlecode.iterm2";
        let policy = |terminal_keys, browser_keys| {
            Policy::new(
                vec![chrome.into(), terminal.into()],
                Some(vec!["google.com".into()]),
                Some(terminal_keys),
                browser_keys,
            )
            .unwrap()
        };
        let accepts = |policy: &Policy, app: &str, window: Option<u32>, domain: Option<&str>| {
            let sample = serde_json::json!({"application":app, "window":window, "domain":domain, "recent":true});
            policy.decode(&serde_json::to_vec(&sample).unwrap()).is_ok()
        };
        let terminal_only = policy(true, false);
        assert!(accepts(&terminal_only, terminal, Some(1), None));
        assert!(!accepts(
            &terminal_only,
            chrome,
            Some(1),
            Some("google.com")
        ));
        let browser_only = policy(false, true);
        assert!(accepts(&browser_only, chrome, Some(1), Some("google.com")));
        assert!(!accepts(&browser_only, chrome, None, Some("google.com")));
        assert!(!accepts(&browser_only, chrome, Some(1), None));
        assert!(!accepts(
            &browser_only,
            chrome,
            Some(1),
            Some("unshared.invalid")
        ));
        assert!(!accepts(&browser_only, terminal, Some(1), None));
        assert!(!accepts(
            &browser_only,
            terminal,
            Some(1),
            Some("google.com")
        ));
    }
}

#[cfg(all(test, target_os = "macos"))]
mod jxa_tests {
    use std::process::Command;

    use super::{BROWSERS, ContextChanges, DesktopContextKind, Duration, Instant, Policy};

    fn run_fixture(fixture: &str) -> std::io::Result<String> {
        let output = Command::new("/usr/bin/osascript")
            .args([
                "-l",
                "JavaScript",
                "-e",
                include_str!("context.js"),
                "-e",
                fixture,
            ])
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    #[test]
    fn browser_filter_runs_in_the_system_helper_before_any_url_can_leave_it() {
        let fixture = r#"
function run() {
  function read(mode, url, domains) {
    const app = { id: "com.google.Chrome" };
    const tab = { url: () => { if (mode !== "normal") throw Error("private"); return url; } };
    const win = { id: () => 1, visible: () => true, minimized: () => false, mode: () => mode, activeTab: tab };
    const browser = () => ({ windows: { 0: win, byId: () => win } });
    const page = browserWindow(app, domains, browser);
    return page && page.domain;
  }
  return JSON.stringify([
    read("normal", "https://user:token@Google.com/search?q=private#fragment", ["google.com"]),
    read("normal", "https://google.com.unshared.invalid/", ["google.com"]),
    read("incognito", "https://google.com/", ["google.com"]),
    read("normal", "file://google.com/private", ["google.com"]),
    read("normal", "https://google.com/", []),
    browserWindow({id:"com.google.Chrome"}, ["google.com"], () => { throw Error("denied"); })
  ]);
}"#;
        assert_eq!(
            run_fixture(fixture).unwrap(),
            r#"["google.com",null,null,null,null,null]"#
        );
    }

    #[test]
    fn browser_recency_is_read_only_with_a_shared_domain_and_explicit_permission() {
        let fixture = r#"
function foreground() { return {id: "com.google.Chrome", pid: 1}; }
function frontWindow() { return 75; }
function unlocked() { return true; }
let sites, reads, signal;
function browserWindow() { return {id: 1, domain: sites.length > 1 ? sites.shift() : sites[0]}; }
function keyboardRecency(lookback) { reads++; if (lookback !== 0.75) throw Error("lookback"); return signal; }
function run() {
    const chrome = foreground().id;
    function check(enabled, domains, keySignal, mode) {
        sites = domains; reads = 0; signal = keySignal;
        const args = [[chrome], ["google.com"], [], [chrome], enabled];
        const data = JSON.parse(observe([JSON.stringify(args), mode, "0.75"]));
        return [reads, data && data.domain, data && data.recent];
    }
    return JSON.stringify([
        check(false, ["google.com"], true, "domain"),
        check(true, [null], true, "domain"),
        check(true, ["google.com", "google.com"], true, "domain"),
        check(true, ["google.com", null], true, "domain"),
        check(true, ["google.com"], null, "domain"),
        check(true, [], true, "application")
    ]);
}"#;
        assert_eq!(
            run_fixture(fixture).unwrap(),
            r#"[[0,"google.com",false],[0,null,false],[1,"google.com",true],[1,null,null],[1,null,null],[0,null,false]]"#
        );
    }

    #[test]
    fn chrome_suggestions_do_not_hide_a_short_burst_on_a_shared_page() {
        let fixture = r#"
let time, key, host, popup = 10;
function unlocked() { return true; }
function foreground() { return {id: "com.google.Chrome", pid: 1}; }
function frontWindow() { return popup++; }
function browserWindow() { return {id: 42, domain: host}; }
function keyboardRecency(lookback) { return time - key < lookback; }
function run() {
    const chrome = foreground().id;
    const args = JSON.stringify([[chrome], ["www.google.com"], [], [chrome], true]);
    return JSON.stringify([
        [0, null, -20, 0],
        [1, "www.google.com", 0.9, 1],
        [2, "www.google.com", 1.5, 1],
        [3, "www.google.com", 1.5, 2]
    ].map(([now, domain, last, lookback]) => {
        time = now; host = domain; key = last;
        return JSON.parse(observe([args, "domain", String(lookback)]));
    }));
}"#;
        let policy = Policy::new(
            vec![BROWSERS[0].to_owned()],
            Some(vec!["www.google.com".into()]),
            None,
            true,
        )
        .unwrap();
        let samples: Vec<serde_json::Value> =
            serde_json::from_str(&run_fixture(fixture).unwrap()).unwrap();
        let start = Instant::now();
        let mut changes = ContextChanges::default();
        let events: Vec<_> = samples
            .iter()
            .zip(0..)
            .filter_map(|(payload, second)| {
                let sample = policy
                    .decode(&serde_json::to_vec(payload).unwrap())
                    .unwrap();
                changes
                    .update(sample, start + Duration::from_secs(second))
                    .map(|e| (e.kind, e.domain))
            })
            .collect();
        assert_eq!(
            events,
            [
                (DesktopContextKind::ForegroundChanged, None),
                (
                    DesktopContextKind::DomainChanged,
                    Some("www.google.com".into())
                ),
                (
                    DesktopContextKind::KeyboardActivity,
                    Some("www.google.com".into())
                ),
            ]
        );
    }
}
