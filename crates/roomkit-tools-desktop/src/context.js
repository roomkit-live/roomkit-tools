// macOS JXA. Only the bundle ID, an opaque window number, an approved
// domain and a boolean may cross the helper's output boundary.
ObjC.import("AppKit");
ObjC.import("CoreGraphics");

function unlocked() {
    const session = $.CGSessionCopyCurrentDictionary();
    if (!session) return false;
    const info = ObjC.castRefToObject(session);
    if (info.isNil()) return false;
    const flag = key => !!ObjC.unwrap(info.objectForKey($(key)));
    return flag("kCGSSessionOnConsoleKey") && flag("kCGSessionLoginDoneKey") &&
        !flag("CGSSessionScreenIsLocked");
}

function foreground() {
    const app = $.NSWorkspace.sharedWorkspace.frontmostApplication;
    return app.isNil() ? null : { id: ObjC.unwrap(app.bundleIdentifier), pid: app.processIdentifier };
}

function frontWindow(pid) {
    // Read only numeric keys. The dictionaries may also contain window titles.
    const list = ObjC.castRefToObject($.CGWindowListCopyWindowInfo(
        $.kCGWindowListOptionOnScreenOnly | $.kCGWindowListExcludeDesktopElements, 0));
    for (let i = 0; i < list.count; ++i) {
        const w = list.objectAtIndex(i);
        const number = key => Number(ObjC.unwrap(w.objectForKey($(key))));
        if (number("kCGWindowOwnerPID") === pid && number("kCGWindowLayer") === 0)
            return number("kCGWindowNumber");
    }
    return null;
}

function approvedDomain(app, domains, browser = Application) {
    if (!domains.length) return null;
    try {
        const windows = browser(app.id).windows;
        const win = windows.byId(windows[0].id());
        if (win.mode() !== "normal") return null;
        const url = $.NSURLComponents.componentsWithString($(win.activeTab.url()));
        if (url.isNil() || !["http", "https"].includes(ObjC.unwrap(url.scheme))) return null;
        const host = (ObjC.unwrap(url.host) || "").toLowerCase();
        return domains.find(domain => host === domain) || null;
    } catch (_) { return null; }
}

function keyboardRecency() {
    try {
        ObjC.import("Carbon");
        if ($.IsSecureEventInputEnabled()) return null;
        return $.CGEventSourceSecondsSinceLastEventType(
            $.kCGEventSourceStateCombinedSessionState, $.kCGEventKeyDown) < 2;
    } catch (_) { return false; }
}

function observe(argv) {
    const [apps, domains, terminals, browsers, browserKeyboard] = JSON.parse(argv[0]);
    if (!unlocked()) return "null";
    const app = foreground();
    if (!app || !apps.includes(app.id)) return "null";
    const window = frontWindow(app.pid);
    const readDomain = argv[1] === "domain" && browsers.includes(app.id);
    let domain = readDomain ? approvedDomain(app, domains) : null;
    let recent = false;
    if (window !== null && (terminals.includes(app.id) || (browserKeyboard && domain !== null))) {
        recent = keyboardRecency();
        // Secure input clears the baseline before another observation can report activity.
        if (recent === null) return "null";
        if (recent && domain !== null && approvedDomain(app, domains) !== domain) {
            // Tabs can change without a foreground window change.
            domain = null;
            recent = false;
        }
    }
    const current = foreground();
    if (!current || app.pid !== current.pid || !unlocked() || window !== frontWindow(app.pid))
        return "null";
    return JSON.stringify({ application: app.id, window, domain, recent });
}

function run(argv) { return observe(argv); }
