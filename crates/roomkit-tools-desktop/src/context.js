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

function browserWindow(app, domains, browser = Application) {
    if (!domains.length) return null;
    try {
        const windows = browser(app.id).windows;
        const rawId = windows[0].id();
        const id = Number(rawId);
        if (!Number.isInteger(id) || id <= 0 || id > 0xffffffff) return null;
        const win = windows.byId(rawId);
        if (!win.visible() || win.minimized()) return null;
        const snapshot = { id, domain: null };
        if (win.mode() !== "normal") return snapshot;
        const url = $.NSURLComponents.componentsWithString($(win.activeTab.url()));
        if (url.isNil() || !["http", "https"].includes(ObjC.unwrap(url.scheme))) return snapshot;
        const host = (ObjC.unwrap(url.host) || "").toLowerCase();
        snapshot.domain = domains.find(domain => host === domain) || null;
        return snapshot;
    } catch (_) { return null; }
}

function keyboardRecency(lookback) {
    try {
        ObjC.import("Carbon");
        if ($.IsSecureEventInputEnabled()) return null;
        return $.CGEventSourceSecondsSinceLastEventType(
            $.kCGEventSourceStateCombinedSessionState, $.kCGEventKeyDown) < lookback;
    } catch (_) { return false; }
}

function observe(argv) {
    const [apps, domains, terminals, browsers, browserKeyboard] = JSON.parse(argv[0]);
    if (!unlocked()) return "null";
    const app = foreground();
    if (!app || !apps.includes(app.id)) return "null";
    const readDomain = argv[1] === "domain" && browsers.includes(app.id);
    const page = readDomain ? browserWindow(app, domains) : null;
    // Chrome's suggestions can create temporary layer-zero system windows.
    // Its own document window stays the same while the person is typing.
    const window = page ? { browser: page.id } : frontWindow(app.pid);
    const domain = page && page.domain;
    let recent = false;
    if (window !== null && (terminals.includes(app.id) || (browserKeyboard && domain !== null))) {
        recent = keyboardRecency(Number(argv[2]));
        // Secure input clears the baseline before another observation can report activity.
        if (recent === null) return "null";
    }
    if (page) {
        const confirmed = browserWindow(app, domains);
        if (!confirmed || confirmed.id !== page.id || confirmed.domain !== domain) return "null";
    } else if (window !== frontWindow(app.pid)) return "null";
    const current = foreground();
    if (!current || app.pid !== current.pid || !unlocked()) return "null";
    return JSON.stringify({ application: app.id, window, domain, recent });
}

function run(argv) { return observe(argv); }
