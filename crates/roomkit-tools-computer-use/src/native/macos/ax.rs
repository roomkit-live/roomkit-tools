//! Accessibility observations and input of the unique matching window of one process.
mod input;
use super::super::{Result, Window, check, stale, tree};
pub(super) use input::perform;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFGetTypeID, CFNumber, CFRetained, CFString, CFType, CFTypeID,
};
use roomkit_tools_core::ToolError;
use std::ptr::NonNull;
use tokio_util::sync::CancellationToken;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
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
    fn AXValueGetValue(value: &CFType, kind: u32, out: &mut [f64; 2]) -> bool;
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
        _ => Err(stale()),
    }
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
        // SAFETY: validated AX element. A successful Copy transfers a retained CF value.
        unsafe {
            if !present(AXUIElementCopyAttributeValue(
                &self.object,
                &CFString::from_str(key),
                &mut ptr,
            ))? {
                return Ok(None);
            }
            Ok(NonNull::new(ptr).map(|p| CFRetained::from_raw(p)))
        }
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
                || !AXValueGetValue(&value, kind, &mut pair)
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
}

impl tree::Element for Element {
    fn public_role(&self) -> Result<Option<String>> {
        let Some(role) = self.text("AXRole")? else {
            return Ok(None);
        };
        if !role.starts_with("AX")
            || !role.chars().all(|c| c.is_ascii_alphanumeric())
            || role == "AXSecureTextField"
            || self.text("AXSubrole")?.as_deref() == Some("AXSecureTextField")
            || self.attribute("AXProtectedContent")?.is_some_and(|flag| {
                flag.downcast_ref::<CFBoolean>()
                    .is_none_or(CFBoolean::as_bool)
            })
        {
            return Ok(None);
        }
        Ok(Some(role))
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

fn locate(window: &Window, cancel: &CancellationToken) -> Result<(Element, Element)> {
    // SAFETY: a non-prompting, argument-free trust check.
    if !unsafe { AXIsProcessTrusted() } {
        return Err(denied());
    }
    let pid = window.target.pid;
    // SAFETY: process came from the live CG window. Create returns ownership.
    let app = unsafe {
        CFRetained::from_raw(NonNull::new(AXUIElementCreateApplication(pid)).ok_or_else(stale)?)
    };
    let app = Element::new(app, pid)?;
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
    let root = matched.ok_or_else(stale)?;
    if !window.title.is_empty()
        && let Some(ax_title) = root.text("AXTitle")?
        && !ax_title.is_empty()
        && ax_title != window.title
    {
        return Err(stale());
    }
    Ok((app, root))
}

pub(super) fn read(window: &Window, cancel: &CancellationToken) -> Result<(String, bool)> {
    let (_, root) = locate(window, cancel)?;
    let observed = tree::read(root.clone(), cancel)?;
    if !root.matches(window)? {
        return Err(stale());
    }
    Ok(observed)
}
