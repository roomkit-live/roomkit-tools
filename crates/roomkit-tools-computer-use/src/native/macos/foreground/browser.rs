//! Browser operations for a supervised foreground host. Never use shell
//! arguments, the clipboard or blind keyboard sequences to open a URL.
use super::{Result, ax, events, stale};
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_foundation::{NSString, NSURL};
use roomkit_tools_core::ToolError;
use url::Url;

fn invalid() -> ToolError {
    ToolError::InvalidInput("Expected an HTTP(S) address without credentials.".into())
}

pub(super) fn address(raw: &str) -> Result<Url> {
    if raw.len() > 4096
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
        || raw.contains('\\')
    {
        return Err(invalid());
    }
    let url = Url::parse(raw).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    Ok(url)
}

pub(super) fn search(endpoint: &str, query: &str) -> Result<Url> {
    let mut url = address(endpoint)?;
    if url.scheme() != "https"
        || url.query().is_some()
        || url.fragment().is_some()
        || query.trim().is_empty()
        || query.len() > 1024
        || query.chars().any(char::is_control)
    {
        return Err(ToolError::InvalidInput("Invalid web search.".into()));
    }
    url.query_pairs_mut().append_pair("q", query);
    Ok(url)
}

pub(super) fn open(url: &Url, verify: impl Fn() -> Result<()>) -> Result<()> {
    let target = NSURL::URLWithString(&NSString::from_str(url.as_str())).ok_or_else(invalid)?;
    events::ready()?;
    verify()?;
    NSWorkspace::sharedWorkspace()
        .openURL(&target)
        .then_some(())
        .ok_or_else(|| ToolError::UnsupportedResource("Cannot open this web address.".into()))
}

pub(super) fn focused(pid: i32) -> bool {
    pid > 0
        && ax::focused_pid() == Some(pid)
        && NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            .and_then(|app| app.bundleIdentifier())
            .is_some_and(|id| {
                matches!(
                    id.to_string().as_str(),
                    "com.apple.Safari"
                        | "com.apple.SafariTechnologyPreview"
                        | "com.google.Chrome"
                        | "org.mozilla.firefox"
                        | "com.microsoft.edgemac"
                        | "com.brave.Browser"
                        | "company.thebrowser.Browser"
                        | "com.vivaldi.Vivaldi"
                        | "com.operasoftware.Opera"
                )
            })
}

pub(super) fn back(pid: i32, verify: impl Fn() -> Result<()>) -> Result<()> {
    events::foreground(Some(("[", &["cmd".into()])), "", || {
        verify()?;
        focused(pid).then_some(()).ok_or_else(stale)
    })
}

#[test]
fn only_web_addresses_and_one_query_parameter_are_allowed() {
    for bad in [
        "file:///etc/hosts",
        "javascript:alert(1)",
        "data:text/plain,test",
        "https://user:secret@example.org",
        "https://example.org/\nx",
        "--args",
    ] {
        assert!(address(bad).is_err());
    }
    let url = "https://example.org/a?b=1";
    assert_eq!(address(url).unwrap().as_str(), url);
    assert!(search(url, "x").is_err());
    assert!(search("http://example.org", "x").is_err());
    let query = "musique & café #1?x=y";
    let url = search("https://example.org/", query).unwrap();
    assert_eq!(url.host_str(), Some("example.org"));
    assert_eq!(
        url.query_pairs().collect::<Vec<_>>(),
        [("q".into(), query.into())]
    );
}
