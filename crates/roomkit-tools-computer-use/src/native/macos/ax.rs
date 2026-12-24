//! Accessibility observations and input of the unique matching window of one process.
mod input;
pub(super) mod mouse;
use super::super::{Result, Window, check, stale, tree};
pub(in crate::native) use input::keyboard_target;
pub(super) use input::perform;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFGetTypeID, CFNumber, CFRange, CFRetained, CFString, CFType, CFTypeID,
    CFURL,
};
use roomkit_tools_core::ToolError;
use std::ptr::NonNull;
use tokio_util::sync::CancellationToken;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateSystemWide() -> *mut CFType;
    fn AXUIElementCreateApplication(pid: i32) -> *mut CFType;
    fn AXUIElementGetTypeID() -> CFTypeID;
    fn AXUIElementGetPid(element: &CFType, pid: &mut i32) -> i32;
    fn AXUIElementSetMessagingTimeout(element: &CFType, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(e: &CFType, key: &CFString, value: &mut *mut CFType) -> i32;
    fn AXUIElementGetAttributeValueCount(e: &CFType, key: &CFString, count: &mut isize) -> i32;
    fn AXUIElementCopyAttributeValues(
        e: &CFType,
        key: &CFString,
        start: isize,
        count: isize,
        out: &mut *mut CFType,
    ) -> i32;
    fn AXValueGetTypeID() -> CFTypeID;
    fn AXValueGetValue(value: &CFType, kind: u32, out: *mut std::ffi::c_void) -> bool;
}

fn denied() -> ToolError {
    ToolError::AccessRefused(
        "Grant Accessibility to the host application in System Settings > Privacy & Security."
            .into(),
    )
}

fn present(status: i32) -> Result<bool> {
    match status {
        0 => Ok(true),
        -25205 | -25212 => Ok(false), // Unsupported attribute or no value.
        -25211 => Err(denied()),
        -25204 => Err(ToolError::UnsupportedResource(
            "Application did not answer Accessibility.".into(),
        )),
        // Keep the numeric OS status. No attribute values, titles or URLs.
        _ => Err(ToolError::UnsupportedResource(format!(
            "macOS Accessibility failed (AX status {status})."
        ))),
    }
}

fn is_finder(pid: i32) -> bool {
    objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        .and_then(|app| app.bundleIdentifier())
        .is_some_and(|id| id.to_string() == "com.apple.finder")
}

// Finder returns kAXErrorFailure for absent metadata even on a live window.
// Keep failures on focus, protection, input and file names fatal.
fn optional_finder_attribute(role: Option<&str>, key: &str) -> bool {
    matches!(
        (role, key),
        (Some("AXWindow" | "AXOutline"), "AXValue")
            | (Some("AXImage"), "AXDescription")
            | (Some("AXGroup"), "AXSubrole")
    )
}

#[derive(Clone)]
struct Element {
    object: CFRetained<CFType>,
    pid: i32,
}

impl Element {
    fn new(object: CFRetained<CFType>, pid: i32) -> Result<Self> {
        let mut actual = 0;
        // SAFETY: only pass AX objects to AX functions. All references are live.
        unsafe {
            if CFGetTypeID(Some(&object)) != AXUIElementGetTypeID()
                || AXUIElementGetPid(&object, &mut actual) != 0
                || actual != pid
            {
                return Err(stale());
            }
            AXUIElementSetMessagingTimeout(&object, 0.5);
        }
        Ok(Self { object, pid })
    }

    fn attribute(&self, key: &str) -> Result<Option<CFRetained<CFType>>> {
        let mut ptr = std::ptr::null_mut();
        // SAFETY: validated AX element and live key for this synchronous call.
        let status = unsafe {
            AXUIElementCopyAttributeValue(&self.object, &CFString::from_str(key), &mut ptr)
        };
        if status == -25200
            && matches!(key, "AXValue" | "AXDescription" | "AXSubrole")
            && is_finder(self.pid)
            && optional_finder_attribute(self.text("AXRole")?.as_deref(), key)
        {
            return Ok(None);
        }
        // SwiftUI toolbar buttons (e.g. Calculator's sidebar and mode)
        // can return kAXErrorFailure for a missing subrole. Otherwise
        // even a lookup elsewhere in the window aborts. public_role
        // still checks AXProtectedContent on the button.
        if status == -25200
            && key == "AXSubrole"
            && self.text("AXRole")?.as_deref() == Some("AXButton")
            && self.child("AXParent")?.text("AXRole")?.as_deref() == Some("AXToolbar")
        {
            return Ok(None);
        }
        if !present(status)? {
            return Ok(None);
        }
        // SAFETY: A successful Copy transfers a retained CF value.
        Ok(NonNull::new(ptr).map(|p| unsafe { CFRetained::from_raw(p) }))
    }

    fn text(&self, key: &str) -> Result<Option<String>> {
        let Some(value) = self.attribute(key)? else {
            return Ok(None);
        };
        if let Some(text) = value.downcast_ref::<CFString>() {
            return Ok(Some(text.to_string()));
        }
        Ok(value
            .downcast_ref::<CFNumber>()
            .and_then(CFNumber::as_f64)
            .map(|n| n.to_string()))
    }

    fn elements(&self, key: &str, limit: usize) -> Result<(Vec<Self>, bool)> {
        let key = CFString::from_str(key);
        let mut total = 0;
        let mut ptr = std::ptr::null_mut();
        // SAFETY: both calls use a live element and attribute. The output of
        // Copy is owned. We check its type before reading its CF objects.
        let (array, more) = unsafe {
            if !present(AXUIElementGetAttributeValueCount(
                &self.object,
                &key,
                &mut total,
            ))? || total == 0
            {
                return Ok((vec![], false));
            }
            if limit == 0 {
                return Ok((vec![], true));
            }
            let count = total.min(isize::try_from(limit).map_err(|_| stale())?);
            if !present(AXUIElementCopyAttributeValues(
                &self.object,
                &key,
                0,
                count,
                &mut ptr,
            ))? {
                return Err(stale());
            }
            let owned = CFRetained::from_raw(NonNull::new(ptr).ok_or_else(stale)?);
            (
                owned.downcast::<CFArray>().map_err(|_| stale())?,
                total > count,
            )
        };
        // SAFETY: AXWindows and AXChildren return CF objects retained by the array.
        let items = unsafe { array.cast_unchecked::<CFType>() };
        let children = items
            .iter()
            .take(limit)
            .map(|v| Self::new(v, self.pid))
            .collect::<Result<_>>()?;
        Ok((children, more))
    }

    fn selection(&self) -> Option<(usize, usize)> {
        let value = self.attribute("AXSelectedTextRange").ok()??;
        let mut range = CFRange::new(0, 0);
        // SAFETY: kAXValueTypeCFRange (4) writes one CFRange to the live output.
        // An unsupported selection is a missing observation, never a caret at 0.
        unsafe {
            if CFGetTypeID(Some(&value)) != AXValueGetTypeID()
                || !AXValueGetValue(&value, 4, std::ptr::from_mut(&mut range).cast())
            {
                return None;
            }
        }
        Some((
            range.location.try_into().ok()?,
            range.length.try_into().ok()?,
        ))
    }

    fn pair(&self, key: &str, kind: u32) -> Result<Option<[f64; 2]>> {
        let Some(value) = self.attribute(key)? else {
            return Ok(None);
        };
        let mut pair = [0.0; 2];
        // SAFETY: kAXValueTypeCGPoint (1) and CGSize (2) both consist of two
        // CGFloat values on 64-bit macOS. AXValueGetValue verifies the type.
        unsafe {
            if CFGetTypeID(Some(&value)) != AXValueGetTypeID()
                || !matches!(kind, 1 | 2)
                || !AXValueGetValue(&value, kind, std::ptr::from_mut(&mut pair).cast())
            {
                return Ok(None);
            }
        }
        Ok(Some(pair))
    }

    fn matches(&self, window: &Window) -> Result<bool> {
        let (Some([x, y]), Some([w, h])) = (self.pair("AXPosition", 1)?, self.pair("AXSize", 2)?)
        else {
            return Ok(false);
        };
        Ok([x, y, w, h]
            .iter()
            .zip(window.frame)
            .all(|(a, b)| (a - b).abs() <= 1.0))
    }

    // Whether it hides its content, as a password field does.
    fn secure(&self, role: &str) -> Result<bool> {
        Ok(role == "AXSecureTextField"
            || self.text("AXSubrole")?.as_deref() == Some("AXSecureTextField")
            || self.attribute("AXProtectedContent")?.is_some_and(|flag| {
                flag.downcast_ref::<CFBoolean>()
                    .is_none_or(CFBoolean::as_bool)
            }))
    }
}

impl tree::Element for Element {
    fn public_role(&self) -> Result<Option<String>> {
        let Some(role) = self.text("AXRole")? else {
            return Ok(None);
        };
        if !role.starts_with("AX")
            || !role.chars().all(|c| c.is_ascii_alphanumeric())
            || self.secure(&role)?
        {
            return Ok(None);
        }
        Ok(Some(role))
    }

    fn origin(&self, role: &str) -> Result<Option<String>> {
        if !matches!(role, "AXLink" | "AXWebArea") {
            return Ok(None);
        }
        let Some(raw) = self.attribute("AXURL")? else {
            return Ok(None);
        };
        let Some(url) = raw.downcast_ref::<CFURL>() else {
            return Ok(None);
        };
        let (Some(scheme), Some(host)) = (url.scheme(), url.host_name()) else {
            return Ok(None);
        };
        let scheme = scheme.to_string().to_ascii_lowercase();
        let host = host.to_string().to_ascii_lowercase();
        if !matches!(scheme.as_str(), "https" | "http")
            || host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        {
            return Ok(None);
        }
        let port = url.port_number();
        let suffix = if matches!(
            (scheme.as_str(), port),
            (_, -1) | ("https", 443) | ("http", 80)
        ) {
            String::new()
        } else {
            format!(":{port}")
        };
        Ok(Some(format!("{scheme}://{host}{suffix}")))
    }

    fn labels(&self) -> Result<Vec<String>> {
        let mut labels = Vec::new();
        for key in ["AXTitle", "AXDescription", "AXValue"] {
            if let Some(label) = self.text(key)?
                && !label.is_empty()
                && !labels.contains(&label)
            {
                labels.push(label);
            }
        }
        Ok(labels)
    }

    fn children(&self, limit: usize) -> Result<(Vec<Self>, bool)> {
        self.elements("AXChildren", limit)
    }
}

// Chrome appends its name to the AX title and can elide the middle
// of long titles in the corresponding WindowServer entry.
fn title_matches(window: &Window, title: &str) -> bool {
    if title == window.title || window.title.is_empty() || title.is_empty() {
        return true;
    }
    if window.application.as_deref() != Some("Google Chrome") {
        return false;
    }
    let Some(full) = title.strip_suffix(" - Google Chrome") else {
        return false;
    };
    if full == window.title {
        return true;
    }
    window.title.split_once('…').is_some_and(|(first, last)| {
        !first.is_empty()
            && !last.is_empty()
            && full.len() > first.len() + last.len()
            && full.starts_with(first)
            && full.ends_with(last)
    })
}

fn system_wide() -> Result<CFRetained<CFType>> {
    // SAFETY: the trust check does not prompt. Create transfers ownership.
    unsafe {
        if !AXIsProcessTrusted() {
            return Err(denied());
        }
        Ok(CFRetained::from_raw(
            NonNull::new(AXUIElementCreateSystemWide()).ok_or_else(stale)?,
        ))
    }
}

// A non-activating panel can own the keyboard while a different process
// owns the menu bar. Read the focused element directly from the system.
pub(super) fn focused_pid() -> Option<i32> {
    focused_element().ok().flatten().map(|element| element.pid)
}

fn focused_element() -> Result<Option<Element>> {
    let system = system_wide()?;
    let key = CFString::from_str("AXFocusedUIElement");
    let mut ptr = std::ptr::null_mut();
    let mut pid = 0;
    // SAFETY: Copy returns an owned attribute. Validate its type before
    // asking AX for the owning process. No text field value is read.
    unsafe {
        if !present(AXUIElementCopyAttributeValue(&system, &key, &mut ptr))? {
            return Ok(None);
        }
        let value = CFRetained::from_raw(NonNull::new(ptr).ok_or_else(stale)?);
        if CFGetTypeID(Some(&value)) != AXUIElementGetTypeID()
            || AXUIElementGetPid(&value, &mut pid) != 0
            || pid <= 0
        {
            return Err(stale());
        }
        Element::new(value, pid).map(Some)
    }
}

fn application(pid: i32) -> Result<Element> {
    // SAFETY: a non-prompting, argument-free trust check.
    if !unsafe { AXIsProcessTrusted() } {
        return Err(denied());
    }
    // SAFETY: process came from macOS. Create returns ownership.
    let app = unsafe {
        CFRetained::from_raw(NonNull::new(AXUIElementCreateApplication(pid)).ok_or_else(stale)?)
    };
    Element::new(app, pid)
}

// An autocomplete popup can be the top Quartz window while the browser
// underneath still owns keyboard focus. Only reorder adjacent windows of
// that frontmost process when AX identifies exactly one matching frame.
pub(super) fn prefer_focused_window(windows: &mut [Window]) {
    let [first, second, ..] = windows else { return };
    let pid = first.target.pid;
    // Finder's inline rename editor may appear above the focused folder as
    // a separate, titled Quartz surface. Preserve the same PID, foreground,
    // and unique focused-frame checks for it as for autocomplete popups.
    if second.target.pid != pid || (!first.title.is_empty() && !is_finder(pid)) {
        return;
    }
    let Ok(app) = application(pid) else { return };
    if !app.property("AXFrontmost").unwrap_or(false) {
        return;
    }
    let Ok(focus) = app.child("AXFocusedWindow") else {
        return;
    };
    let mut matching = windows
        .iter()
        .take_while(|w| w.target.pid == pid)
        .enumerate()
        .filter(|(_, w)| focus.matches(w).unwrap_or(false));
    if let Some((index, _)) = matching.next()
        && matching.next().is_none()
        && let Some(group) = windows.get_mut(..=index)
    {
        group.rotate_right(1);
    }
}

fn locate_frame(window: &Window, cancel: &CancellationToken) -> Result<(Element, Element)> {
    let app = application(window.target.pid)?;
    let (windows, more) = app.elements("AXWindows", crate::MAX_WINDOWS)?;
    if more {
        return Err(stale());
    }
    let mut matched = None;
    for item in windows {
        check(cancel)?;
        if item.matches(window)? {
            if matched.is_some() {
                return Err(ToolError::UnsupportedResource(
                    "Multiple windows share this frame. Move the target and inspect again.".into(),
                ));
            }
            matched = Some(item);
        }
    }
    let root = matched.ok_or_else(|| {
        ToolError::UnsupportedResource("No Accessibility window matches the desktop frame.".into())
    })?;
    Ok((app, root))
}

fn locate(window: &Window, cancel: &CancellationToken) -> Result<(Element, Element)> {
    let (app, root) = locate_frame(window, cancel)?;
    if let Some(ax_title) = root.text("AXTitle")?
        && !title_matches(window, &ax_title)
    {
        return Err(ToolError::UnsupportedResource(
            "Accessibility and desktop window titles differ.".into(),
        ));
    }
    Ok((app, root))
}

fn request_page(app: &Element, window: &Window) -> bool {
    // A running Chromium browser can expose only its toolbar until an assistive
    // client queries the application's role. Request it without setting any
    // accessibility flags. The renderer may populate the page asynchronously.
    if matches!(
        window.application.as_deref(),
        Some(
            "Google Chrome"
                | "Chromium"
                | "Brave Browser"
                | "Microsoft Edge"
                | "Arc"
                | "Opera"
                | "Vivaldi"
        )
    ) {
        drop(app.attribute("AXRole"));
        return true;
    }
    false
}

pub(super) fn read(window: &Window, cancel: &CancellationToken) -> Result<(String, bool)> {
    let (app, root) = locate(window, cancel)?;
    request_page(&app, window);
    let observed = tree::read(root.clone(), cancel)?;
    if !root.matches(window)? {
        return Err(ToolError::UnsupportedResource(
            "Accessibility window moved during inspection.".into(),
        ));
    }
    Ok(observed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::Target;

    #[test]
    fn ax_diagnostics_distinguish_os_errors_from_stale_handles() {
        assert!(
            matches!(present(-25200), Err(ToolError::UnsupportedResource(message))
            if message.contains("AX status -25200"))
        );
        assert!(matches!(present(-25211), Err(ToolError::AccessRefused(_))));
        assert!(matches!(present(-25212), Ok(false)));
        assert!(matches!(present(-25205), Ok(false)));
    }

    #[test]
    fn finder_exceptions_only_cover_display_metadata() {
        assert!(optional_finder_attribute(Some("AXOutline"), "AXValue"));
        assert!(optional_finder_attribute(Some("AXWindow"), "AXValue"));
        assert!(optional_finder_attribute(Some("AXImage"), "AXDescription"));
        assert!(optional_finder_attribute(Some("AXGroup"), "AXSubrole"));
        assert!(!optional_finder_attribute(Some("AXTextField"), "AXValue"));
        assert!(!optional_finder_attribute(Some("AXTextField"), "AXSubrole"));
        assert!(!optional_finder_attribute(
            Some("AXGroup"),
            "AXProtectedContent"
        ));
        assert!(!optional_finder_attribute(
            Some("AXWindow"),
            "AXFocusedWindow"
        ));
    }

    #[test]
    fn chrome_titles_require_both_visible_ends_and_the_exact_application_suffix() {
        let mut window = Window {
            application: Some("Google Chrome".into()),
            title: "RoomKit".into(),
            frame: [0.0; 4],
            target: Target {
                pid: 1,
                number: 1,
                started: (1, 1),
            },
        };
        assert!(title_matches(&window, "RoomKit - Google Chrome"));
        assert!(!title_matches(&window, "RoomKit - Another App"));
        window.title = "Room…Kit".into();
        assert!(title_matches(&window, "Room Test Kit - Google Chrome"));
        assert!(!title_matches(&window, "Different Kit - Google Chrome"));
        assert!(!title_matches(&window, "Room Test - Google Chrome"));
        window.application = Some("Another App".into());
        assert!(!title_matches(&window, "Room Test Kit - Google Chrome"));
    }
}
