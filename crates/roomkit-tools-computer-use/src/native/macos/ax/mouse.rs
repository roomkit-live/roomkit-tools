//! Resolve visual targets through system hit testing. Only this explicit host
//! capability, never a window action, posts to the physical pointer.
#[cfg(feature = "macos-desktop")]
pub mod inspect;
use super::super::{events, started, visible};
use super::{AXUIElementGetPid, Element, Result, application, check, system_wide};
use crate::native::{
    cursor,
    mouse::Request,
    tree::{self, Element as _},
};
use objc2_app_kit::{NSEvent, NSRunningApplication};
use objc2_core_foundation::{CFRetained, CFType, CFURL, CGPoint};
use objc2_core_graphics::{
    CGDisplayBounds, CGEvent as Event, CGEventField, CGEventFlags, CGEventSource,
    CGEventSourceStateID, CGEventTapLocation, CGEventType as Kind, CGMainDisplayID, CGMouseButton,
};
use objc2_foundation::NSString;
use roomkit_tools_core::ToolError;
use serde_json::{Value, json};
use std::{
    hash::{BuildHasher, RandomState},
    ptr::NonNull,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

unsafe extern "C" {
    fn AXUIElementCopyElementAtPosition(
        system: &CFType,
        x: f32,
        y: f32,
        out: &mut *mut CFType,
    ) -> i32;
}

fn changed() -> ToolError {
    ToolError::UnsupportedResource(
        "Mouse target unavailable or changed. Observe the screen again.".into(),
    )
}

fn hit(point: CGPoint) -> Result<Element> {
    let bounds = CGDisplayBounds(CGMainDisplayID());
    if !(0.0..bounds.size.width).contains(&point.x) || !(0.0..bounds.size.height).contains(&point.y)
    {
        return Err(changed());
    }
    let mut raw = std::ptr::null_mut();
    let mut pid = 0;
    // SAFETY: Create and successful Copy transfer ownership. The returned
    // AX element stays live through GetPid and is type checked by Element.
    unsafe {
        let system = system_wide()?;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "AX accepts bounded desktop coordinates as floats"
        )]
        let result =
            AXUIElementCopyElementAtPosition(&system, point.x as f32, point.y as f32, &mut raw);
        if result != 0 {
            return Err(changed());
        }
        let object = CFRetained::from_raw(NonNull::new(raw).ok_or_else(changed)?);
        if AXUIElementGetPid(&object, &mut pid) != 0 || pid <= 0 {
            return Err(changed());
        }
        Element::new(object, pid)
    }
}

struct Target {
    id: String,
    application: String,
}

impl Target {
    fn resolve(salt: &RandomState, point: CGPoint, item: &Element) -> Result<Self> {
        let role = item.public_role()?.ok_or_else(|| {
            ToolError::AccessRefused("Cannot point at a protected control.".into())
        })?;
        let pid = item.pid;
        let process = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            .ok_or_else(changed)?;
        let subrole = item.text("AXSubrole")?;
        let title = item.text("AXTitle")?;
        let name = if process
            .bundleIdentifier()
            .is_some_and(|b| b.to_string() == "com.apple.dock")
        {
            if subrole.as_deref() != Some("AXApplicationDockItem") {
                return Err(changed());
            }
            title.clone()
        } else {
            process.localizedName().map(|n| n.to_string())
        };
        let application = name
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or_else(changed)?;
        let text = if role == "AXStaticText" || (role == "AXTextField" && super::is_finder(pid)) {
            item.text("AXValue")?
        } else {
            None
        };
        let position = format!("{},{}", point.x, point.y);
        let fingerprint = salt.hash_one((
            &position,
            CGMainDisplayID(),
            pid,
            started(pid).ok_or_else(changed)?,
            role,
            subrole,
            title,
            text,
            item.attribute("AXURL")?.as_deref(),
            &*item.object,
        ));
        Ok(Self {
            id: format!("{position},{fingerprint:016x}"),
            application,
        })
    }

    fn report(self) -> Value {
        json!({"target_id":self.id, "application":self.application})
    }
}

fn dock(salt: &RandomState, cancel: &CancellationToken) -> Result<Value> {
    let processes = NSRunningApplication::runningApplicationsWithBundleIdentifier(
        &NSString::from_str("com.apple.dock"),
    );
    if processes.count() != 1 {
        return Err(changed());
    }
    let process = processes.objectAtIndex(0);
    let path = process
        .executableURL()
        .and_then(|url| url.path())
        .ok_or_else(changed)?;
    if path.to_string() != "/System/Library/CoreServices/Dock.app/Contents/MacOS/Dock" {
        return Err(changed());
    }
    let root = application(process.processIdentifier())?;
    let mut entries = Vec::new();
    for list in root.elements("AXChildren", 8)?.0 {
        if list.text("AXRole")?.as_deref() != Some("AXList") {
            continue;
        }
        let (items, more) = list.elements("AXChildren", crate::MAX_WINDOWS)?;
        if more {
            return Err(changed());
        }
        for item in items {
            check(cancel)?;
            let [x, y] = item.pair("AXPosition", 1)?.ok_or_else(changed)?;
            let [width, height] = item.pair("AXSize", 2)?.ok_or_else(changed)?;
            let p = CGPoint::new((x + width / 2.0).floor(), (y + height / 2.0).floor());
            // Keep separators and non-app items in place. Never skip over a
            // neighbour and silently choose the next available application.
            let target = if item.text("AXSubrole")?.as_deref() == Some("AXApplicationDockItem")
                && hit(p).is_ok_and(|found| found.object == item.object)
            {
                let entry = Target::resolve(salt, p, &item)?;
                json!({"target_id":entry.id, "application":entry.application,
                    "running":item.property("AXIsApplicationRunning")?})
            } else {
                Value::Null
            };
            entries.push((p, target));
        }
        break;
    }
    if !entries.iter().any(|(_, item)| !item.is_null()) {
        return Err(changed());
    }
    let first = entries.first().ok_or_else(changed)?.0;
    let last = entries.last().ok_or_else(changed)?.0;
    let horizontal = (first.x - last.x).abs() >= (first.y - last.y).abs();
    let axis = |p: CGPoint| if horizontal { p.x } else { p.y };
    entries.sort_by(|a, b| axis(a.0).total_cmp(&axis(b.0)));
    let items: Vec<_> = entries.into_iter().map(|(_, item)| item).collect();
    Ok(json!({"axis": if horizontal {"horizontal"} else {"vertical"}, "items":items}))
}

fn normalized(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

// Hit testing can return the text or icon inside a button. A different
// control or a covering window at the same point must never receive the click.
fn contains_hit(control: &Element, hit: &Element) -> Result<bool> {
    let mut item = hit.clone();
    for _ in 0..=32 {
        if item.pid != control.pid || item.public_role()?.is_none() {
            return Ok(false);
        }
        if item.object == control.object {
            return Ok(true);
        }
        let Some(parent) = item.attribute("AXParent")? else {
            break;
        };
        item = Element::new(parent, control.pid)?;
    }
    Ok(false)
}

// The printed symbol and the spoken name can differ (e.g. "+" and
// "Ajouter"). Only use the system Calculator's stable button identifiers
// in that app. Other applications keep exact visible-label matching.
fn calculator_key(label: &str) -> Option<&'static str> {
    Some(match label {
        "+" => "Add",
        "-" | "−" => "Subtract",
        "×" | "*" => "Multiply",
        "÷" | "/" => "Divide",
        "=" => "Equals",
        "%" => "Percent",
        "ac" => "AllClear",
        _ => return None,
    })
}

// Finder's icon view exposes the name on AXImage. Require both the
// filename and file URL to avoid matching decorative or toolbar images.
fn finder_name(filename: &str, name: &str) -> bool {
    filename == name || (!name.contains('.') && filename.strip_suffix(".pdf") == Some(name))
}

fn matches_control(
    node: &Element,
    finder: bool,
    exact: bool,
    key: Option<&str>,
    name: &str,
) -> Result<bool> {
    let role = node.public_role()?;
    if finder && role.as_deref() == Some("AXImage") {
        return Ok(node
            .text("AXFilename")?
            .is_some_and(|f| finder_name(&normalized(&f), name))
            && node
                .attribute("AXURL")?
                .as_ref()
                .and_then(|v| v.downcast_ref::<CFURL>())
                .and_then(CFURL::scheme)
                .is_some_and(|v| v.to_string() == "file"));
    }
    if !exact {
        return Ok(role.as_deref() == Some("AXButton")
            && key.is_some()
            && node.text("AXIdentifier")?.as_deref() == key);
    }
    // Finder sidebar items are static text inside a row.
    Ok((finder && role.as_deref() == Some("AXStaticText"))
        || matches!(
            role.as_deref(),
            Some(
                "AXLink"
                    | "AXButton"
                    | "AXPopUpButton"
                    | "AXMenuButton"
                    | "AXCheckBox"
                    | "AXRadioButton"
                    | "AXTextField"
                    | "AXComboBox"
                    | "AXTab"
            )
        ))
}

fn labeled(salt: &RandomState, label: &str, cancel: &CancellationToken) -> Result<Value> {
    let windows = visible(None, cancel)?;
    let front = windows.first().ok_or_else(changed)?;
    let app = application(front.target.pid)?;
    if !app.property("AXFrontmost")? {
        return Err(changed());
    }
    let window = app.child("AXFocusedWindow")?;
    let name = normalized(label);
    let key = calculator_key(&name).filter(|_| {
        NSRunningApplication::runningApplicationWithProcessIdentifier(app.pid)
            .and_then(|p| p.bundleIdentifier())
            .is_some_and(|id| id.to_string() == "com.apple.calculator")
    });
    let finder = super::is_finder(app.pid);
    let mut matches = Vec::new();
    let chromium = super::request_page(&app, front);
    for attempt in 0..=1 {
        if attempt != 0 {
            // Retry observation only, never the gesture, on a cold renderer.
            std::thread::sleep(Duration::from_millis(100));
            check(cancel)?;
            if !app.property("AXFrontmost")?
                || app.child("AXFocusedWindow")?.object != window.object
            {
                return Err(changed());
            }
        }
        let (_, truncated) = tree::visit(window.clone(), cancel, |_, node, first| {
            let label = first.map(normalized);
            let exact = label.as_deref() == Some(name.as_str());
            if exact || key.is_some() || (finder && label.is_some_and(|f| finder_name(&f, &name))) {
                matches.push((node.clone(), exact));
            }
        })?;
        if truncated {
            return Err(ToolError::UnsupportedResource(
                "Incomplete control list. Inspect the screen.".into(),
            ));
        }
        if !chromium || !matches.is_empty() {
            break;
        }
    }
    let mut found = None;
    for (node, exact) in matches {
        check(cancel)?;
        if !matches_control(&node, finder, exact, key, &name)? {
            continue;
        }
        let (Some([x, y]), Some([w, h])) = (node.pair("AXPosition", 1)?, node.pair("AXSize", 2)?)
        else {
            continue;
        };
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        let point = CGPoint::new((x + w / 2.0).floor(), (y + h / 2.0).floor());
        let Ok(at) = hit(point) else { continue };
        if !contains_hit(&node, &at)? {
            continue;
        }
        // Chromium initially reports the button itself, then its text child
        // after the renderer responds. Bind the hit used by the gesture only
        // if it still belongs to this exact control.
        let at = if chromium {
            std::thread::sleep(Duration::from_millis(35));
            check(cancel)?;
            let current = hit(point)?;
            if !contains_hit(&node, &current)? {
                return Err(changed());
            }
            current
        } else {
            at
        };
        if found.is_some() {
            return Err(ToolError::UnsupportedResource(
                "Multiple visible controls share that label.".into(),
            ));
        }
        let target = Target::resolve(salt, point, &at)?;
        found = Some(
            json!({"target_id":target.id, "application":target.application,
            "point":[point.x, point.y]}),
        );
    }
    if !app.property("AXFrontmost")? || app.child("AXFocusedWindow")?.object != window.object {
        return Err(changed());
    }
    found.ok_or_else(|| {
        ToolError::UnsupportedResource("No visible control matches that label.".into())
    })
}

fn pointer() -> Result<CGPoint> {
    Ok(Event::location(Some(
        &*Event::new(None).ok_or_else(changed)?,
    )))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Main display points are bounded and nonnegative"
)]
pub(in crate::native::macos) fn current_point() -> Option<(u32, u32)> {
    let p = pointer().ok()?;
    let size = CGDisplayBounds(CGMainDisplayID()).size;
    ((0.0..size.width).contains(&p.x) && (0.0..size.height).contains(&p.y))
        .then_some((p.x as u32, p.y as u32))
}

fn near(a: CGPoint, b: CGPoint) -> bool {
    (a.x - b.x).hypot(a.y - b.y) <= 2.0
}

fn other_button_down() -> bool {
    [CGMouseButton::Right, CGMouseButton::Center]
        .into_iter()
        .any(|button| CGEventSource::button_state(CGEventSourceStateID::HIDSystemState, button))
}

fn ready(previous: CGPoint, expected: CGPoint, cancel: &CancellationToken) -> Result<()> {
    // Quartz posts asynchronously. If the last move is still pending, wait
    // briefly without sending anything. Any other displacement stops the gesture.
    for attempt in 0..=4 {
        check(cancel)?;
        events::ready()?;
        if other_button_down() {
            break;
        }
        let at = pointer()?;
        if near(at, expected) {
            return Ok(());
        }
        if attempt == 4 || !near(at, previous) {
            break;
        }
        std::thread::sleep(Duration::from_millis(6));
    }
    Err(ToolError::AccessRefused(
        "Local input is active. Mouse gesture stopped.".into(),
    ))
}

fn mouse_event(kind: Kind, point: CGPoint, count: i64) -> Result<CFRetained<Event>> {
    let button = match kind {
        Kind::RightMouseDown | Kind::RightMouseUp => CGMouseButton::Right,
        _ => CGMouseButton::Left,
    };
    let e = Event::new_mouse_event(None, kind, point, button).ok_or_else(changed)?;
    Event::set_flags(Some(&e), CGEventFlags::empty());
    if kind != Kind::MouseMoved {
        Event::set_integer_value_field(Some(&e), CGEventField::MouseEventClickState, count);
    }
    Ok(e)
}

fn wheel_event(
    end: CGPoint,
    unit: objc2_core_graphics::CGScrollEventUnit,
    dx: i32,
    dy: i32,
) -> Result<CFRetained<Event>> {
    let event = Event::new_scroll_wheel_event2(None, unit, 2, dy, dx, 0).ok_or_else(changed)?;
    Event::set_location(Some(&event), end);
    Event::set_flags(Some(&event), CGEventFlags::empty());
    Ok(event)
}

fn gesture(
    salt: &RandomState,
    queue: Option<&cursor::Queue>,
    id: &str,
    clicks: u8,
    wheel: Option<(i32, i32)>,
    cancel: &CancellationToken,
) -> Result<Value> {
    let mut fields = id.split(',');
    let mut coord = || {
        fields
            .next()
            .and_then(|v| v.parse::<f64>().ok())
            .ok_or_else(changed)
    };
    let end = CGPoint::new(coord()?, coord()?);
    let verify = || {
        if Target::resolve(salt, end, &hit(end)?)?.id != id {
            return Err(changed());
        }
        Ok(())
    };
    verify()?;
    let emit = |p: CGPoint, phase: &str| {
        if let Some(q) = queue {
            cursor::push(
                q,
                json!({"window":0,"frame":[0,0,0,0],"action":"mouse","phase":phase,"point":[p.x,p.y]}),
            );
        }
    };
    let start = pointer()?;
    let mut previous = start;
    let mut last = start;
    // Keep nearby movements short, while long crossings stay visible.
    let distance = (end.x - start.x).hypot(end.y - start.y);
    let steps = match distance {
        d if d < 2.0 => 1,
        d if d < 160.0 => 8,
        d if d < 500.0 => 13,
        _ => 19,
    };
    for step in 1..=steps {
        let t = f64::from(step) / f64::from(steps);
        let u = t * t * (3.0 - 2.0 * t);
        let p = CGPoint::new(
            start.x + (end.x - start.x) * u,
            start.y + (end.y - start.y) * u,
        );
        let event = mouse_event(Kind::MouseMoved, p, 0)?;
        ready(previous, last, cancel)?;
        Event::post(CGEventTapLocation::HIDEventTap, Some(&event));
        emit(p, "move");
        previous = last;
        last = p;
        std::thread::sleep(Duration::from_millis(16));
    }
    // Recheck the hit after hover effects and before sending any button pair.
    std::thread::sleep(Duration::from_millis(55));
    verify()?;
    ready(end, end, cancel)?;
    deliver(end, clicks, wheel, cancel, verify, emit)
}

// The host owns the visual target. Share the actual button and wheel events
// with NativeMouse without exposing a coordinate bypass to model tools.
pub(in crate::native::macos) fn foreground(
    point: (u32, u32),
    clicks: u8,
    lines: i32,
    verify: impl Fn() -> Result<()>,
) -> Result<()> {
    let wheel = if lines == 0 {
        None
    } else {
        Some((0, lines.checked_neg().ok_or_else(changed)?))
    };
    let cancel = CancellationToken::new();
    let end = position(point, &cancel, &verify)?;
    if clicks == 0 && wheel.is_none() {
        return Ok(());
    }
    hover(end, &cancel, &verify)?;
    let status = deliver(end, clicks, wheel, &cancel, verify, |_, _| {})?;
    if status.get("error").is_some() {
        return Err(ToolError::AccessRefused(
            "The click sequence was interrupted.".into(),
        ));
    }
    Ok(())
}

fn pixel_event(at: CGPoint, dx: i32, dy: i32) -> Result<CFRetained<Event>> {
    if (dx, dy) == (0, 0) || dx.unsigned_abs().max(dy.unsigned_abs()) > 10_000 {
        return Err(ToolError::InvalidInput(
            "Expected a nonzero scroll of at most 10000 pixels per axis.".into(),
        ));
    }
    // Quartz signs are opposite to the host convention on both axes.
    wheel_event(at, objc2_core_graphics::CGScrollEventUnit::Pixel, -dx, -dy)
}

pub(in crate::native::macos) fn scroll_pixels(
    point: (u32, u32),
    dx: i32,
    dy: i32,
    verify: impl Fn() -> Result<()>,
) -> Result<()> {
    let at = CGPoint::new(point.0.into(), point.1.into());
    let wheel = pixel_event(at, dx, dy)?;
    let cancel = CancellationToken::new();
    position(point, &cancel, &verify)?;
    hover(at, &cancel, &verify)?;
    ready(at, at, &cancel)?;
    verify()?;
    Event::post(CGEventTapLocation::HIDEventTap, Some(&wheel));
    Ok(())
}

fn position(
    point: (u32, u32),
    cancel: &CancellationToken,
    verify: &impl Fn() -> Result<()>,
) -> Result<CGPoint> {
    let end = CGPoint::new(f64::from(point.0), f64::from(point.1));
    let size = CGDisplayBounds(CGMainDisplayID()).size;
    if end.x >= size.width || end.y >= size.height {
        return Err(changed());
    }
    let start = pointer()?;
    let event = mouse_event(Kind::MouseMoved, end, 0)?;
    verify()?;
    ready(start, start, cancel)?;
    Event::post(CGEventTapLocation::HIDEventTap, Some(&event));
    Ok(end)
}

fn hover(end: CGPoint, cancel: &CancellationToken, verify: &impl Fn() -> Result<()>) -> Result<()> {
    std::thread::sleep(Duration::from_millis(20));
    ready(end, end, cancel)?;
    verify()
}

// Allocate both events before touching the button. The host may lose focus
// or cancel the task as soon as the application receives mouse-down.
fn press(
    point: (u32, u32),
    kinds: (Kind, Kind),
    verify: impl Fn() -> Result<()>,
) -> Result<CFRetained<Event>> {
    let cancel = CancellationToken::new();
    let end = position(point, &cancel, &verify)?;
    hover(end, &cancel, &verify)?;
    let down = mouse_event(kinds.0, end, 1)?;
    let up = mouse_event(kinds.1, end, 1)?;
    ready(end, end, &cancel)?;
    Event::post(CGEventTapLocation::HIDEventTap, Some(&down));
    Ok(up)
}

pub(in crate::native::macos) fn right_click(
    point: (u32, u32),
    verify: impl Fn() -> Result<()>,
) -> Result<()> {
    let up = press(point, (Kind::RightMouseDown, Kind::RightMouseUp), verify)?;
    Event::post(CGEventTapLocation::HIDEventTap, Some(&up));
    Ok(())
}

/// Check local input before a host adapter emits a foreground event.
pub(in crate::native::macos) fn check_input(at: Option<(u32, u32)>) -> Result<()> {
    events::ready()?;
    if other_button_down() {
        return Err(changed());
    }
    if let Some((x, y)) = at
        && !near(pointer()?, CGPoint::new(f64::from(x), f64::from(y)))
    {
        return Err(changed());
    }
    Ok(())
}

/// One primary press owned by a supervised desktop writer. Dropping the
/// guard sends the matching release even when the target has disappeared.
#[must_use]
pub struct PointerHold {
    release: Option<Box<dyn FnOnce() -> Result<()>>>,
    point: CGPoint,
    pid: i32,
    started: Instant,
}

impl std::fmt::Debug for PointerHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PointerHold")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

impl PointerHold {
    pub(in crate::native::macos) fn begin(
        point: (u32, u32),
        pid: i32,
        verify: impl Fn() -> Result<()>,
    ) -> Result<Self> {
        let up = press(point, (Kind::LeftMouseDown, Kind::LeftMouseUp), verify)?;
        Ok(Self::from_release(point, pid, move || {
            if let Some(clock) = Event::new(None) {
                Event::set_timestamp(Some(&up), Event::timestamp(Some(&clock)));
            }
            Event::post(CGEventTapLocation::HIDEventTap, Some(&up));
            Ok(())
        }))
    }

    /// Supervise a primary press sent by another desktop driver. The release
    /// callback must send only the matching up event, even after cancellation.
    pub fn from_release(
        point: (u32, u32),
        pid: i32,
        release: impl FnOnce() -> Result<()> + 'static,
    ) -> Self {
        Self {
            release: Some(Box::new(release)),
            point: CGPoint::new(f64::from(point.0), f64::from(point.1)),
            pid,
            started: Instant::now(),
        }
    }

    /// Call each frame. Releases after 650 ms and returns true once released.
    ///
    /// # Errors
    /// Releases early and stops on Escape, modifiers, pointer movement,
    /// another button press or a change of foreground application.
    pub fn poll(&mut self) -> Result<bool> {
        if self.release.is_none() {
            return Ok(true);
        }
        // Opening a menu can change the hit at the original point. Only
        // release there, never resolve or activate a new menu item here.
        let active = events::modifiers_idle().is_ok()
            && !other_button_down()
            && pointer().is_ok_and(|p| near(p, self.point))
            && crate::ForegroundInput::foreground_pid() == Some(self.pid);
        self.advance(active, self.started.elapsed())
    }

    fn advance(&mut self, active: bool, elapsed: Duration) -> Result<bool> {
        if active && elapsed < Duration::from_millis(650) {
            return Ok(false);
        }
        self.release()?;
        if active { Ok(true) } else { Err(changed()) }
    }

    fn release(&mut self) -> Result<()> {
        self.release.take().map_or(Ok(()), |release| release())
    }
}

// Prepare the release before pressing. A failed verification or an event
// allocation error drops the guard with its release still at the origin.
pub(in crate::native::macos) fn drag(
    from: (u32, u32),
    to: (u32, u32),
    pid: i32,
    verify: impl Fn() -> Result<()>,
) -> Result<()> {
    let end = CGPoint::new(to.0.into(), to.1.into());
    let size = CGDisplayBounds(CGMainDisplayID()).size;
    if from == to || end.x >= size.width || end.y >= size.height {
        return Err(changed());
    }
    let up = press(from, (Kind::LeftMouseDown, Kind::LeftMouseUp), &verify)?;
    PointerHold::finish_drag(
        from,
        to,
        pid,
        verify,
        |(x, y)| {
            let event = mouse_event(Kind::LeftMouseDragged, CGPoint::new(x.into(), y.into()), 1)?;
            Event::post(CGEventTapLocation::HIDEventTap, Some(&event));
            Ok(())
        },
        |(x, y)| {
            Event::set_location(Some(&up), CGPoint::new(x.into(), y.into()));
            Event::post(CGEventTapLocation::HIDEventTap, Some(&up));
            Ok(())
        },
    )
}

type Point = (u32, u32);

impl PointerHold {
    /// Complete a supervised drag after the driver has sent the primary down.
    /// Use the same driver for movement and the one matching release.
    ///
    /// # Errors
    /// On interruption release at the origin, never at an unverified drop target.
    pub fn finish_drag(
        from: Point,
        to: Point,
        pid: i32,
        verify: impl Fn() -> Result<()>,
        motion: impl FnMut(Point) -> Result<()>,
        release: impl FnOnce(Point) -> Result<()>,
    ) -> Result<()> {
        drag_path(
            from,
            to,
            |(x, y)| {
                std::thread::sleep(Duration::from_millis(8));
                events::modifiers_idle()?;
                if other_button_down()
                    || !near(pointer()?, CGPoint::new(x.into(), y.into()))
                    || crate::ForegroundInput::foreground_pid() != Some(pid)
                {
                    return Err(changed());
                }
                verify()
            },
            motion,
            release,
        )
    }
}

struct DragRelease<F: FnOnce(Point) -> Result<()>> {
    point: Point,
    send: Option<F>,
}

impl<F: FnOnce(Point) -> Result<()>> Drop for DragRelease<F> {
    fn drop(&mut self) {
        if let Some(release) = self.send.take() {
            drop(release(self.point));
        }
    }
}

fn drag_path(
    from: Point,
    to: Point,
    verify: impl Fn(Point) -> Result<()>,
    mut motion: impl FnMut(Point) -> Result<()>,
    release: impl FnOnce(Point) -> Result<()>,
) -> Result<()> {
    let mut guard = DragRelease {
        point: from,
        send: Some(release),
    };
    let mut previous = from;
    for step in 1..=12 {
        let axis = |start: u32, end: u32| {
            let (a, b) = (u64::from(start), u64::from(end));
            u32::try_from((a * (12 - step) + b * step + 6) / 12).map_err(|_| changed())
        };
        let next = (axis(from.0, to.0)?, axis(from.1, to.1)?);
        verify(previous)?;
        motion(next)?;
        previous = next;
    }
    verify(to)?;
    guard.send.take().ok_or_else(changed)?(to)
}

impl Drop for PointerHold {
    fn drop(&mut self) {
        drop(self.release());
    }
}

fn deliver(
    end: CGPoint,
    clicks: u8,
    wheel: Option<(i32, i32)>,
    cancel: &CancellationToken,
    verify: impl Fn() -> Result<()>,
    emit: impl Fn(CGPoint, &str),
) -> Result<Value> {
    if let Some((dx, dy)) = wheel {
        let event = wheel_event(end, objc2_core_graphics::CGScrollEventUnit::Line, dx, dy)?;
        ready(end, end, cancel)?;
        Event::post(CGEventTapLocation::HIDEventTap, Some(&event));
        emit(end, "scroll");
        return Ok(json!({"sent":"mouse_scroll","verified":false}));
    }
    let mut started = Instant::now();
    let mut sent = "mouse_move";
    for count in 1..=clicks {
        // Each click needs a matched down/up pair with the same click count.
        // Never suspend or check cancellation inside a pair.
        if count > 1 {
            std::thread::sleep(Duration::from_millis(55));
        }
        let prepare = || {
            if count > 1 {
                check(cancel)?;
                verify()?;
            }
            let down = mouse_event(Kind::LeftMouseDown, end, count.into())?;
            let up = mouse_event(Kind::LeftMouseUp, end, count.into())?;
            ready(end, end, cancel)?;
            // A slow accessibility lookup must not turn the pair into a late single click.
            if count > 1 && started.elapsed().as_secs_f64() >= NSEvent::doubleClickInterval() {
                return Err(changed());
            }
            Ok((down, up))
        };
        let (down, up) = match prepare() {
            Ok(pair) => pair,
            Err(err) if count == 1 => return Err(err),
            Err(_) => {
                let error = if count == 2 {
                    "Only the first click was sent. Check the screen before continuing."
                } else {
                    "Only two clicks were sent. Check the screen before continuing."
                };
                return Ok(json!({"sent":sent,"verified":false,"error":error}));
            }
        };
        started = Instant::now();
        Event::post(CGEventTapLocation::HIDEventTap, Some(&down));
        Event::post(CGEventTapLocation::HIDEventTap, Some(&up));
        if count == 1 {
            sent = "mouse_click";
            emit(end, "click");
        } else if count == 2 {
            sent = "mouse_double_click";
            emit(end, "double_click");
        } else {
            sent = "mouse_triple_click";
            emit(end, "triple_click");
        }
    }
    Ok(json!({"sent":sent,"verified":false}))
}

pub(in crate::native) fn dispatch_mouse(
    salt: &RandomState,
    queue: Option<&cursor::Queue>,
    request: Request,
    cancel: &CancellationToken,
) -> Result<Value> {
    objc2::rc::autoreleasepool(|_| match request {
        Request::Dock => dock(salt, cancel),
        Request::Label(label) => labeled(salt, &label, cancel),
        Request::Pixel([x, y, width, height]) => {
            if x >= width || y >= height {
                return Err(ToolError::InvalidInput(
                    "Pixel outside the screen image.".into(),
                ));
            }
            let size = CGDisplayBounds(CGMainDisplayID()).size;
            let scale = |v: u32, pixels: u32, extent: f64| {
                ((f64::from(v) + 0.5) * extent / f64::from(pixels)).floor()
            };
            let p = CGPoint::new(scale(x, width, size.width), scale(y, height, size.height));
            Ok(Target::resolve(salt, p, &hit(p)?)?.report())
        }
        Request::Perform(id, click) => gesture(salt, queue, &id, u8::from(click), None, cancel),
        Request::DoubleClick(id) => gesture(salt, queue, &id, 2, None, cancel),
        Request::Scroll(id, dx, dy) => gesture(salt, queue, &id, 0, Some((dx, dy)), cancel),
    })
}

#[cfg(test)]
mod tests {
    use super::{CGEventField, CGPoint, Duration, Event, Kind, PointerHold, mouse_event};
    use super::{calculator_key, finder_name, normalized};

    #[test]
    fn pixel_scroll_preserves_axes_and_reverses_quartz_signs() {
        let point = CGPoint::new(120., 70.);
        let event = super::pixel_event(point, 40, -80).unwrap();
        assert_eq!(Event::location(Some(&event)), point);
        for (field, value) in [
            (CGEventField::ScrollWheelEventPointDeltaAxis1, 80),
            (CGEventField::ScrollWheelEventPointDeltaAxis2, -40),
        ] {
            assert_eq!(Event::integer_value_field(Some(&event), field), value);
        }
        for (dx, dy) in [(0, 0), (0, 10_001), (i32::MIN, 1)] {
            assert!(super::pixel_event(point, dx, dy).is_err());
        }
    }

    #[test]
    fn triple_click_pairs_share_the_click_state() {
        for count in 1..=3 {
            for kind in [Kind::LeftMouseDown, Kind::LeftMouseUp] {
                let event = mouse_event(kind, CGPoint::new(75., 83.), count).unwrap();
                assert_eq!(
                    Event::integer_value_field(Some(&event), CGEventField::MouseEventClickState),
                    count
                );
            }
        }
    }

    #[test]
    fn drag_releases_once_at_destination_or_at_origin_on_interruption() {
        let start = (20, 40);
        let end = (140, 100);
        for interrupted in [true, false] {
            let mut moves = Vec::new();
            let mut releases = Vec::new();
            let result = super::drag_path(
                start,
                end,
                |at| {
                    if interrupted && at != start {
                        Err(super::changed())
                    } else {
                        Ok(())
                    }
                },
                |at| {
                    moves.push(at);
                    Ok(())
                },
                |at| {
                    releases.push(at);
                    Ok(())
                },
            );
            assert_eq!(result.is_err(), interrupted);
            assert_eq!(releases, [if interrupted { start } else { end }]);
            assert_eq!(moves.len(), if interrupted { 1 } else { 12 });
            assert_eq!(moves.last() == Some(&end), !interrupted);
        }
    }

    #[test]
    fn a_failed_drag_step_releases_once_and_a_failed_release_is_never_retried() {
        for failed_step in [true, false] {
            let mut releases = Vec::new();
            let result = super::drag_path(
                (7, 30),
                (3, 0),
                |_| Ok(()),
                |_| {
                    if failed_step {
                        Err(super::changed())
                    } else {
                        Ok(())
                    }
                },
                |at| {
                    releases.push(at);
                    Err(super::changed())
                },
            );
            assert!(result.is_err());
            assert_eq!(releases, [if failed_step { (7, 30) } else { (3, 0) }]);
        }
    }

    #[test]
    fn secondary_click_has_a_matched_pair_at_the_requested_point() {
        let point = CGPoint::new(121.0, 87.0);
        for kind in [Kind::RightMouseDown, Kind::RightMouseUp] {
            let event = mouse_event(kind, point, 1).unwrap();
            assert_eq!(Event::r#type(Some(&event)), kind);
            assert_eq!(Event::location(Some(&event)), point);
            for field in [
                CGEventField::MouseEventButtonNumber,
                CGEventField::MouseEventClickState,
            ] {
                assert_eq!(Event::integer_value_field(Some(&event), field), 1);
            }
        }
    }

    #[test]
    fn hold_releases_once_on_completion_interruption_or_drop() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static RELEASES: AtomicUsize = AtomicUsize::new(0);
        let hold = || {
            PointerHold::from_release((80, 64), 42, || {
                RELEASES.fetch_add(1, Ordering::Relaxed);
                Ok(())
            })
        };
        let mut normal = hold();
        assert!(!normal.advance(true, Duration::from_millis(649)).unwrap());
        assert_eq!(RELEASES.load(Ordering::Relaxed), 0);
        assert!(normal.advance(true, Duration::from_millis(650)).unwrap());
        assert!(normal.poll().unwrap());
        drop(normal);
        assert_eq!(RELEASES.load(Ordering::Relaxed), 1);
        assert!(hold().advance(false, Duration::from_millis(10)).is_err());
        assert_eq!(RELEASES.load(Ordering::Relaxed), 2);
        drop(hold());
        assert_eq!(RELEASES.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn finder_icons_require_the_complete_name_or_a_pdf_stem() {
        assert!(finder_name("rbc", "rbc"));
        assert!(finder_name("2025fr.pdf", "2025fr.pdf"));
        assert!(finder_name("2025fr.pdf", "2025fr"));
        for file in [
            "rbc 2025fr.pdf",
            "2025fr.zip",
            "2025fr.app",
            "2025fr.pdf.app",
            "2025fr-2.pdf",
        ] {
            assert!(!finder_name(file, "2025fr"));
        }
        assert!(!finder_name("2025fr.pdf.pdf", "2025fr.pdf"));
    }

    #[test]
    fn calculator_symbols_match_only_whole_key_labels() {
        for (label, id) in [
            (" + ", "Add"),
            ("−", "Subtract"),
            ("×", "Multiply"),
            ("÷", "Divide"),
            ("=", "Equals"),
            ("AC", "AllClear"),
            ("%", "Percent"),
        ] {
            assert_eq!(calculator_key(&normalized(label)), Some(id));
        }
        for label in ["", "4", "42 + 42", "++", "a c", "C", "Add", "Tout effacer"] {
            assert_eq!(calculator_key(&normalized(label)), None);
        }
    }
}
