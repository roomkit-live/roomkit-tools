//! Read-only inspection at a single point or the focused control.
//! No accessibility actions, window titles or text field values.
use super::{Element, application, hit};
use crate::{DesktopWindow, native::tree::Element as _};
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_core_foundation::{CFNumber, CFURL, CGPoint};
use std::hash::{DefaultHasher, Hash, Hasher};

fn at((x, y): (u32, u32)) -> Option<Element> {
    hit(CGPoint::new(x.into(), y.into())).ok()
}

// The controls that one press activates.
const BUTTONS: &[&str] = &["AXButton", "AXMenuItem", "AXLink", "AXMenuButton"];
// The other controls with a name of their own.
const OTHERS: &[&str] = &[
    "AXCheckBox",
    "AXRadioButton",
    "AXPopUpButton",
    "AXComboBox",
    "AXDisclosureTriangle",
    "AXSlider",
    "AXTextField",
    "AXTextArea",
    "AXMenuBarItem",
    "AXDockItem",
];

fn labels(mut item: Element, roles: &[&[&str]]) -> Option<Vec<String>> {
    // Web content can expose text or an icon below the actual control.
    for _ in 0..=2 {
        match item.public_role().ok()??.as_str() {
            role if roles.iter().any(|known| known.contains(&role)) => {
                return Some(
                    ["AXTitle", "AXDescription", "AXHelp"]
                        .into_iter()
                        .filter_map(|key| item.text(key).ok()?)
                        .collect(),
                );
            }
            "AXStaticText" | "AXImage" | "AXGroup" => item = item.child("AXParent").ok()?,
            _ => return None,
        }
    }
    None
}

/// Read labels of a public button, link or menu item at the requested point.
#[must_use]
pub fn button_labels(point: (u32, u32)) -> Option<Vec<String>> {
    labels(at(point)?, &[BUTTONS])
}

/// Read labels of the control at the requested point. In addition to what
/// [`button_labels`] reads: check boxes, tabs, pop-ups, sliders, text fields,
/// menu titles, and the icons of the Dock and of a launcher. Never what a
/// control contains or its value.
#[must_use]
pub fn control_labels(point: (u32, u32)) -> Option<Vec<String>> {
    let item = at(point)?;
    let labels = labels(item.clone(), &[BUTTONS, OTHERS]);
    if labels
        .iter()
        .flatten()
        .any(|label| !label.trim().is_empty())
    {
        return labels;
    }
    // Only then: a cell can hold a button next to the label of its row.
    icon(&item).map(|(_, label)| vec![label]).or(labels)
}

/// Identifier and label of the cell that holds only this icon and its label.
fn icon(item: &Element) -> Option<(String, String)> {
    let cell = item.child("AXParent").ok()?;
    if cell.public_role().ok()?? != "AXCell" {
        return None;
    }
    let id = cell.text("AXIdentifier").ok()??;
    let (children, more) = cell.elements("AXChildren", 2).ok()?;
    let [_, label] = children.as_slice() else {
        return None;
    };
    if more || label.public_role().ok()?? != "AXStaticText" {
        return None;
    }
    let label = label.text("AXValue").ok()??;
    (!id.is_empty() && !label.is_empty()).then_some((id, label))
}

/// Process owning the system's keyboard focus, when exposed by Accessibility.
#[must_use]
pub fn focused_pid() -> Option<i32> {
    super::super::focused_pid()
}

/// Check whether a previously observed application has terminated or
/// disappeared from the workspace. A hidden window alone is insufficient.
#[must_use]
pub fn application_exited(pid: i32) -> bool {
    pid > 0
        && NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            .is_none_or(|app| app.isTerminated())
}

/// Whether the specified frontmost application currently has a modal
/// window or document sheet. Never inspect the dialog text or its buttons.
#[must_use]
pub fn has_modal_dialog(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    let Ok(app) = application(pid) else {
        return false;
    };
    if !app.property("AXFrontmost").unwrap_or(false) {
        return false;
    }
    // AppKit may keep the document as the focused window while its sheet
    // owns the focused element. AXTopLevelUIElement preserves that distinction.
    let modal = |window: Element| {
        window.property("AXModal").unwrap_or(false)
            || window.text("AXRole").ok().flatten().as_deref() == Some("AXSheet")
    };
    app.child("AXFocusedWindow").is_ok_and(modal)
        || app
            .child("AXFocusedUIElement")
            .and_then(|item| item.child("AXTopLevelUIElement"))
            .is_ok_and(modal)
}

fn focused() -> Option<Element> {
    super::super::focused_element().or_else(|| {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        application(app.processIdentifier())
            .ok()?
            .child("AXFocusedUIElement")
            .ok()
    })
}

/// Read labels of the focused button, link or menu item, including panels.
#[must_use]
pub fn focused_labels() -> Option<Vec<String>> {
    labels(focused()?, &[BUTTONS])
}

/// Whether the control that has the keyboard hides what is typed, as a password
/// field does. Its content is not read. If Accessibility names no text field,
/// this tells whether an application asked macOS to protect the keyboard, as
/// browsers do for the password fields of a page.
#[must_use]
pub fn focused_secure() -> bool {
    focused()
        .and_then(|item| {
            let role = item.text("AXRole").ok()??;
            hides(&role, item.secure(&role).ok()?)
        })
        .unwrap_or_else(keyboard_protected)
}

// None if the control is not known to take a text. A terminal or a password
// manager can protect the keyboard while an ordinary field has the focus.
fn hides(role: &str, secure: bool) -> Option<bool> {
    const TEXT: [&str; 3] = ["AXTextField", "AXTextArea", "AXComboBox"];
    (secure || TEXT.contains(&role)).then_some(secure)
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

fn keyboard_protected() -> bool {
    // SAFETY: it takes no argument and only reads a state of the session.
    unsafe { IsSecureEventInputEnabled() != 0 }
}

#[test]
fn an_ordinary_field_is_not_secure_when_another_application_protects_the_keyboard() {
    for role in ["AXTextField", "AXTextArea", "AXComboBox"] {
        assert_eq!(hides(role, false), Some(false));
        assert_eq!(hides(role, true), Some(true));
    }
    assert_eq!(hides("AXSecureTextField", true), Some(true));
    // The page of a browser that does not describe its fields.
    assert_eq!(hides("AXWebArea", false), None);
}

/// Identify an enabled button on a document sheet, bound to a unique matching
/// window. The returned fingerprint is only for comparing successive samples.
#[must_use]
pub fn sheet_button(point: (u32, u32), windows: &[DesktopWindow]) -> Option<(DesktopWindow, u64)> {
    let button = at(point)?;
    if button.public_role().ok()?? != "AXButton" || !button.property("AXEnabled").ok()? {
        return None;
    }
    let label = button.text("AXTitle").ok()??;
    if label.is_empty() {
        return None;
    }
    let mut node = button.clone();
    for _ in 0..6 {
        node = node.child("AXParent").ok()?;
        match node.public_role().ok()??.as_str() {
            "AXSheet" => {}
            "AXWindow" | "AXApplication" => return None,
            _ => continue,
        }
        let [x, y] = node.pair("AXPosition", 1).ok()??;
        let [width, height] = node.pair("AXSize", 2).ok()??;
        let window = sheet_window(button.pid, point, [x, y, width, height], windows)?;
        let mut key = DefaultHasher::new();
        node.text("AXIdentifier").ok()?.hash(&mut key);
        button.text("AXIdentifier").ok()?.hash(&mut key);
        label.hash(&mut key);
        return Some((window, key.finish()));
    }
    None
}

/// Is the point on the enabled Cmd-Q menu item of the specified process?
#[must_use]
pub fn quit_menu_item(pid: i32, point: (u32, u32)) -> bool {
    let Some(item) = at(point) else {
        return false;
    };
    item.pid == pid
        && item.public_role().ok().flatten().as_deref() == Some("AXMenuItem")
        && item
            .text("AXMenuItemCmdChar")
            .ok()
            .flatten()
            .is_some_and(|key| key.eq_ignore_ascii_case("q"))
        && item
            .attribute("AXMenuItemCmdModifiers")
            .ok()
            .flatten()
            .and_then(|v| v.downcast_ref::<CFNumber>()?.as_i32())
            == Some(0)
        && item.property("AXEnabled").unwrap_or(false)
}

/// Owner of the standard close button at this point, if any.
#[must_use]
pub fn close_owner(point: (u32, u32)) -> Option<i32> {
    let item = at(point)?;
    (item.text("AXSubrole").ok()?? == "AXCloseButton").then_some(item.pid)
}

/// Identify a named menu bar item even when the capture service omits
/// the menu bar window. Compare only at the original screen point.
#[must_use]
pub fn menu_bar_item(point: (u32, u32)) -> Option<u64> {
    let mut item = at(point)?;
    if matches!(
        item.public_role().ok()??.as_str(),
        "AXImage" | "AXStaticText"
    ) {
        item = item.child("AXParent").ok()?;
    }
    if item.public_role().ok()?? != "AXMenuBarItem" {
        return None;
    }
    let name = ["AXIdentifier", "AXTitle", "AXDescription"]
        .into_iter()
        .find_map(|key| item.text(key).ok()?.filter(|s| !s.trim().is_empty()))?;
    let mut hash = DefaultHasher::new();
    (item.pid, &*item.object, name).hash(&mut hash);
    Some(hash.finish())
}

/// Resolve the owner and optional identity of a Dock icon or launcher cell.
/// Compare at the original point only. No neighbouring icons are searched.
#[must_use]
pub fn panel_hit(point: (u32, u32)) -> Option<(i32, Option<u64>)> {
    let item = at(point)?;
    let identity = || {
        item.public_role().ok()??;
        let mut hash = DefaultHasher::new();
        if item.text("AXSubrole").ok()?.as_deref() == Some("AXApplicationDockItem")
            && NSRunningApplication::runningApplicationWithProcessIdentifier(item.pid)?
                .bundleIdentifier()?
                .to_string()
                == "com.apple.dock"
        {
            item.attribute("AXURL")
                .ok()??
                .downcast::<CFURL>()
                .ok()?
                .to_file_path()?
                .hash(&mut hash);
        } else {
            icon(&item)?.hash(&mut hash);
        }
        Some(hash.finish())
    };
    Some((item.pid, identity()))
}

#[expect(
    clippy::float_cmp,
    reason = "Rounded point bounds and u32 coordinates are exact integers"
)]
fn sheet_window(
    pid: i32,
    point: (u32, u32),
    [x, y, width, height]: [f64; 4],
    windows: &[DesktopWindow],
) -> Option<DesktopWindow> {
    let mut matches = windows.iter().filter(|w| {
        w.owner == pid
            && f64::from(w.left) == x.floor().max(0.)
            && f64::from(w.top) == y.floor().max(0.)
            && f64::from(w.right) == (x + width).ceil()
            && f64::from(w.bottom) == (y + height).ceil()
            && (w.left..w.right).contains(&point.0)
            && (w.top..w.bottom).contains(&point.1)
    });
    let window = *matches.next()?;
    if matches.next().is_some() {
        return None;
    }

    Some(window)
}

#[test]
fn sheets_require_unique_geometry_and_owner() {
    let w = DesktopWindow {
        owner: 42,
        id: 7,
        left: 4,
        top: 5,
        right: 24,
        bottom: 26,
    };
    let resolve = |pid, point, windows: &[DesktopWindow]| {
        sheet_window(pid, point, [4.2, 5.3, 19.5, 20.1], windows)
    };
    assert_eq!(resolve(42, (5, 10), &[w]), Some(w));
    assert_eq!(resolve(42, (24, 10), &[w]), None);
    assert_eq!(resolve(41, (5, 10), &[w]), None);
    assert_eq!(
        resolve(42, (5, 10), &[w, DesktopWindow { id: 8, ..w }]),
        None
    );
}
