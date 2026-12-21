//! Resolve each target again through Accessibility before committing input.
use super::super::{Mac, Platform, events};
use super::{Element, Result, check, locate, present, tree};
use crate::native::{Delivery, Snapshot, Window, control::inspect_again};
use crate::{ComputerActInput, ComputerAction, ComputerDeliveryMode};
use objc2_core_foundation::{CFBoolean, CFRetained, CFString, CFType};
use roomkit_tools_core::ToolError;
use std::{ptr::NonNull, time::Duration};
use tokio_util::sync::CancellationToken;

unsafe extern "C" {
    fn AXUIElementSetAttributeValue(element: &CFType, key: &CFString, value: &CFType) -> i32;
    fn AXUIElementPerformAction(element: &CFType, action: &CFString) -> i32;
    fn AXValueCreate(kind: u32, value: &[f64; 2]) -> *mut CFType;
}

fn unsupported() -> ToolError {
    ToolError::UnsupportedResource(
        "The target does not support this accessibility operation.".into(),
    )
}

fn accepted(status: i32) -> Result<()> {
    if !present(status)? {
        return Err(unsupported());
    }
    Ok(())
}

impl Element {
    fn indicate(&self, snapshot: &Snapshot) {
        if snapshot.cursor.is_none() {
            return;
        }
        if let (Ok(Some([x, y])), Ok(Some([w, h]))) =
            (self.pair("AXPosition", 1), self.pair("AXSize", 2))
        {
            let [left, top, width, height] = snapshot.window.frame;
            let p = [x + w / 2.0, y + h / 2.0];
            if w > 0.0
                && h > 0.0
                && (left..left + width).contains(&p[0])
                && (top..top + height).contains(&p[1])
            {
                snapshot.emit("target", Some(p));
            }
        }
    }

    fn set(&self, key: &str, value: &CFType) -> Result<()> {
        // SAFETY: live element, key and typed CF attribute value for this call.
        accepted(unsafe {
            AXUIElementSetAttributeValue(&self.object, &CFString::from_str(key), value)
        })
    }

    fn press(&self, action: &str) -> Result<()> {
        // SAFETY: the element and CF action name outlive the synchronous call.
        accepted(unsafe { AXUIElementPerformAction(&self.object, &CFString::from_str(action)) })
    }

    fn flag(&self, key: &str) -> Result<Option<bool>> {
        Ok(self
            .attribute(key)?
            .and_then(|v| v.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool)))
    }

    pub(super) fn property(&self, key: &str) -> Result<bool> {
        Ok(self.flag(key)? == Some(true))
    }

    pub(super) fn child(&self, key: &str) -> Result<Self> {
        Self::new(self.attribute(key)?.ok_or_else(unsupported)?, self.pid)
    }
}

fn pair(kind: u32, values: [f64; 2]) -> Result<CFRetained<CFType>> {
    if !matches!(kind, 1 | 2) {
        return Err(unsupported());
    }
    // SAFETY: both CGPoint and CGSize are two CGFloat values on macOS.
    // AXValueCreate copies that pair and transfers ownership to us.
    unsafe {
        Ok(CFRetained::from_raw(
            NonNull::new(AXValueCreate(kind, &values)).ok_or_else(unsupported)?,
        ))
    }
}

const ENHANCED_UI: &str = "AXEnhancedUserInterface";
const FOCUSED_ELEMENT: &str = "AXFocusedUIElement";

/// Only constructed when this dispatch found the setting explicitly off.
/// Restore it after delivery, including errors and cancellation.
struct RestoreUi<'a>(&'a Element);

impl Drop for RestoreUi<'_> {
    fn drop(&mut self) {
        drop(self.0.set(ENHANCED_UI, CFBoolean::new(false)));
    }
}

struct Destination<'a> {
    app: Element,
    root: Element,
    window: &'a Window,
    foreground: bool,
    cancel: &'a CancellationToken,
}

impl Destination<'_> {
    fn focused(&self) -> Result<bool> {
        Ok(self.app.child("AXFocusedWindow")?.object == self.root.object)
    }

    fn verify(&self) -> Result<()> {
        check(self.cancel)?;
        if Mac.current(self.window.target)? != *self.window || !self.root.matches(self.window)? {
            return Err(inspect_again());
        }
        if self.foreground && !(self.app.property("AXFrontmost")? && self.focused()?) {
            return Err(ToolError::AccessRefused(
                "The target window lost focus.".into(),
            ));
        }
        check(self.cancel)
    }

    fn raise(&self) -> Result<()> {
        check(self.cancel)?;
        if !self.app.property("AXFrontmost")? {
            self.app.set("AXFrontmost", CFBoolean::new(true))?;
        }
        check(self.cancel)?;
        self.root.press("AXRaise")?;
        for _ in 0..25 {
            check(self.cancel)?;
            if self.app.property("AXFrontmost")? && self.focused()? {
                return self.verify();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(ToolError::AccessRefused(
            "Could not focus the selected window.".into(),
        ))
    }

    // Never send keyboard input based on the frontmost process alone. Verify
    // the focused element belongs to the bound window and has no secure ancestor.
    fn field(&self) -> Result<(Element, Option<RestoreUi<'_>>)> {
        use tree::Element as _;
        if !self.focused()? {
            return Err(unsupported());
        }
        let mut object = self.app.attribute(FOCUSED_ELEMENT)?;
        let mut restore = None;
        // Some embedded web views expose a window but no focused element
        // until a client requests the enhanced accessibility tree.
        if object.is_none() && self.foreground && self.app.flag(ENHANCED_UI)? == Some(false) {
            self.verify()?;
            restore = Some(RestoreUi(&self.app));
            // The setter can return kAXErrorNotImplemented even when it
            // worked. Poll only the focus attribute, never repeat input.
            drop(self.app.set(ENHANCED_UI, CFBoolean::new(true)));
            for _ in 0..12 {
                check(self.cancel)?;
                std::thread::sleep(Duration::from_millis(20));
                object = self.app.attribute(FOCUSED_ELEMENT)?;
                if object.is_some() {
                    break;
                }
            }
        }
        let object = object.ok_or_else(|| {
            ToolError::UnsupportedResource(
                "No focused accessibility element for keyboard input. No input sent.".into(),
            )
        })?;
        let field = Element::new(object, self.app.pid)?;
        let mut node = field.clone();
        for _ in 0..=32 {
            check(self.cancel)?;
            if node.public_role()?.is_none() {
                return Err(ToolError::AccessRefused(
                    "Cannot type into a protected control.".into(),
                ));
            }
            if node.object == self.root.object {
                return Ok((field, restore));
            }
            node = node.child("AXParent")?;
        }
        Err(ToolError::UnsupportedResource(
            "Cannot associate keyboard focus with the bound window.".into(),
        ))
    }

    fn element(&self, snapshot: &Snapshot, row: u32, name: &str) -> Result<&'static str> {
        use tree::Element as _;
        let mut selected = None;
        let (tree, _) = tree::visit(self.root.clone(), self.cancel, |n, item, label| {
            if row == n && label == Some(name) {
                selected = Some(item.clone());
            }
        })?;
        snapshot.check_tree(&tree)?;
        let item = selected.ok_or_else(inspect_again)?;
        let role = item.public_role()?.ok_or_else(inspect_again)?;
        if item.labels()?.first().is_none_or(|label| label != name) {
            return Err(inspect_again());
        }
        item.indicate(snapshot);
        self.verify()?;
        if matches!(role.as_str(), "AXTextField" | "AXTextArea" | "AXComboBox") {
            item.set("AXFocused", CFBoolean::new(true))?;
            Ok("Requested focus on the named field.")
        } else {
            item.press("AXPress")?;
            Ok("Requested the named accessibility action.")
        }
    }

    fn frame(&self, x: i32, y: i32, width: u32, height: u32) -> Result<&'static str> {
        let pos = pair(1, [f64::from(x), f64::from(y)])?;
        let size = pair(2, [f64::from(width), f64::from(height)])?;
        self.verify()?;
        self.root.set("AXPosition", &pos)?;
        check(self.cancel)?;
        if self.root.set("AXSize", &size).is_err() {
            return Ok("Position sent but resizing failed. Inspect the window before continuing.");
        }
        // WindowServer and AX may publish the new frame at different times.
        // Wait briefly for the two views to agree without repeating either write.
        let expected = [
            f64::from(x),
            f64::from(y),
            f64::from(width),
            f64::from(height),
        ];
        for _ in 0..25 {
            check(self.cancel)?;
            if let Ok(now) = Mac.current(self.window.target)
                && now
                    .frame
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| (a - b).abs() <= 1.0)
                && self.root.matches(&now).unwrap_or(false)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok("Requested window position and size. Verify the resulting frame.")
    }
}

// AX reports offsets in UTF-16 units. Predict the edit locally, without
// storing field contents in the snapshot, result or diagnostics.
fn expected_edit(before: &str, selection: Option<(usize, usize)>, text: &str) -> Option<String> {
    let (start, length) = selection.or_else(|| before.is_empty().then_some((0, 0)))?;
    let end = start.checked_add(length)?;
    let mut units: Vec<_> = before.encode_utf16().collect();
    if end > units.len() {
        return None;
    }
    units.splice(start..end, text.encode_utf16());
    let expected = String::from_utf16(&units).ok()?;
    (expected != before).then_some(expected)
}

// Posted events are only a dispatch receipt. Check the original public field
// without replaying input, including after partial or unobservable writes.
fn observe_text(field: &Element, expected: Option<&str>, cancel: &CancellationToken) -> Delivery {
    use tree::Element as _;
    for _ in 0..5 {
        let Some(expected) = expected else { break };
        if cancel.is_cancelled() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        if !matches!(field.public_role(), Ok(Some(_))) {
            break;
        }
        if let Ok(Some(value)) = field.text("AXValue")
            && value == expected
        {
            return Delivery {
                message: "Observed the expected edit in the focused field.",
                effect: "text_observed",
            };
        }
    }
    Delivery {
        message: "Text sent but the edit could not be verified. Inspect before continuing.",
        effect: "text_unconfirmed",
    }
}

// A host integrating a second input engine needs the current OS destination,
// never an AX value or the text of a tab. Require the bound window, a unique
// frame and actual keyboard focus even while the tab title is changing.
pub(in crate::native) fn keyboard_target(
    window: &Window,
    cancel: &CancellationToken,
) -> Result<serde_json::Value> {
    use tree::Element as _;
    let (app, root) = super::locate_frame(window, cancel)?;
    let dest = Destination {
        app,
        root,
        window,
        foreground: true,
        cancel,
    };
    dest.verify()?;
    let (field, _restore) = dest.field()?;
    let text_entry = matches!(
        field.public_role()?.as_deref(),
        Some("AXTextField" | "AXTextArea" | "AXComboBox")
    );
    dest.verify()?;
    events::ready()?;
    Ok(serde_json::json!({
        "pid": window.target.pid, "window_id": window.target.number, "text_entry": text_entry
    }))
}

pub(in crate::native::macos) fn perform(
    snapshot: &Snapshot,
    input: &ComputerActInput,
    cancel: &CancellationToken,
) -> Result<Delivery> {
    let window = &snapshot.window;
    let (app, root) = locate(window, cancel)?;
    let dest = Destination {
        app,
        root,
        window,
        cancel,
        foreground: matches!(input.action, ComputerAction::FocusWindow {})
            || matches!(input.delivery_mode, Some(ComputerDeliveryMode::Foreground)),
    };
    let keyboard = matches!(
        input.action,
        ComputerAction::PressKey { .. } | ComputerAction::TypeText { .. }
    );
    if dest.foreground && !(keyboard && dest.app.property("AXFrontmost")? && dest.focused()?) {
        dest.raise()?;
    }
    dest.verify()?;
    let message = match &input.action {
        ComputerAction::FocusWindow {} => Ok("Verified the selected window has foreground focus."),
        ComputerAction::ClickElement { row, name } => dest.element(snapshot, *row, name),
        ComputerAction::TypeText { text } => {
            use tree::Element as _;
            let (field, _restore) = dest.field()?;
            if !matches!(
                field.public_role()?.as_deref(),
                Some("AXTextField" | "AXTextArea" | "AXComboBox")
            ) {
                return Err(unsupported());
            }
            field.indicate(snapshot);
            // Web views may acknowledge AXSelectedText without changing the page.
            // Never turn literal control characters into shortcuts or a submission.
            if dest.foreground && !text.chars().any(char::is_control) {
                let expected = field
                    .text("AXValue")
                    .ok()
                    .flatten()
                    .and_then(|before| expected_edit(&before, field.selection(), text));
                events::text(window, text, cancel, || {
                    dest.verify()?;
                    if dest.app.child(FOCUSED_ELEMENT)?.object != field.object {
                        return Err(ToolError::UnsupportedResource(
                            "Keyboard focus changed during text delivery.".into(),
                        ));
                    }
                    Ok(())
                })?;
                return Ok(observe_text(&field, expected.as_deref(), cancel));
            }
            dest.verify()?;
            field.set("AXSelectedText", &CFString::from_str(text))?;
            Ok("Requested text insertion through Accessibility. Verify the result.")
        }
        ComputerAction::SetWindowFrame {
            x,
            y,
            width,
            height,
        } => {
            let [left, top, w, h] = window.frame;
            snapshot.emit("target", Some([left + w - 1.0, top + h - 1.0]));
            dest.frame(*x, *y, *width, *height)
        }
        ComputerAction::PressKey { key, modifiers } => {
            let (field, _restore) = dest.field()?;
            field.indicate(snapshot);
            dest.verify()?;
            events::key(window, key, modifiers, cancel)
        }
        ComputerAction::DoubleClick { .. }
        | ComputerAction::RightClick { .. }
        | ComputerAction::Click { .. }
        | ComputerAction::Drag { .. }
        | ComputerAction::Scroll { .. } => {
            events::pointer(snapshot, &input.action, || dest.verify())
        }
    }?;
    Ok(Delivery::sent(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_uses_utf16_and_rejects_split_or_out_of_range_edits() {
        assert_eq!(
            expected_edit("a🎵bc", Some((3, 1)), "é").as_deref(),
            Some("a🎵éc")
        );
        assert_eq!(expected_edit("🎵", Some((1, 0)), "a"), None);
        assert_eq!(expected_edit("x", Some((2, 0)), "a"), None);
        assert_eq!(expected_edit("x", Some((usize::MAX, 1)), "a"), None);
        assert_eq!(expected_edit("x", None, "a"), None);
        assert_eq!(expected_edit("", None, "a").as_deref(), Some("a"));
    }

    #[test]
    fn text_that_was_already_present_is_not_evidence_of_an_edit() {
        assert_eq!(expected_edit("old", Some((0, 3)), "old"), None);
        assert_eq!(
            expected_edit("old", Some((0, 0)), "old").as_deref(),
            Some("oldold")
        );
    }
}
