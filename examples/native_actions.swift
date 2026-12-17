// Sandbox for the native action example. All changes live in this window.
import AppKit

// The companion has its own non-activating window. Nothing drawn here
// participates in the form's hit tests, accessibility rows or captured pixels.
struct Cue: Decodable {
    let action: String
    let name: String?
    let x, y, width, height: Double?
}

func signalHost(_ message: String) {
    FileHandle.standardOutput.write(Data((message + "\n").utf8))
}

final class Companion: NSView {
    private var tip = CGPoint(x: 36, y: 44)
    private var trail: [CGPoint] = []
    private var label = "Ready"
    private var tint = NSColor.systemIndigo
    private var pulse: TimeInterval = 0
    private var timer: Timer?
    private var now: TimeInterval { ProcessInfo.processInfo.systemUptime }
    private var reduceMotion: Bool { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    private func move(to point: CGPoint) {
        if !reduceMotion && tip != point {
            trail.append(tip)
            if trail.count > 9 { trail.removeFirst() }
        }
        tip = point
        needsDisplay = true
    }

    func fly(to target: CGPoint, caption: String) {
        label = caption
        tint = .systemIndigo
        let start = tip
        let began = now
        let duration = reduceMotion ? 0.0 : 0.48
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: 1 / 60, repeats: true) { [weak self] tick in
            guard let self else {
                tick.invalidate()
                return
            }
            let elapsed = now - began
            if elapsed >= duration {
                tick.invalidate()
                move(to: target)
                flash(caption, color: .systemIndigo)
                signalHost("landed")
                return
            }
            let t = elapsed / duration
            let u = t * t * (3 - 2 * t)
            let arc = min(26, hypot(target.x - start.x, target.y - start.y) * 0.14)
            move(
                to: CGPoint(
                    x: start.x + (target.x - start.x) * u,
                    y: start.y + (target.y - start.y) * u + sin(.pi * u) * arc))
        }
    }

    func flash(_ caption: String, color: NSColor) {
        label = caption
        tint = color
        pulse = now
        needsDisplay = true
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: 1 / 60, repeats: true) { [weak self] tick in
            guard let self else {
                tick.invalidate()
                return
            }
            if !trail.isEmpty { trail.removeFirst() }
            needsDisplay = true
            if now - pulse >= 0.48 { tick.invalidate() }
        }
    }

    // A drag follows only the events actually received by this window.
    func track(_ point: CGPoint) {
        move(to: point)
        label = "Dragging"
        tint = .systemTeal
    }

    func checkLanding(_ event: NSEvent) {
        let point = event.locationInWindow
        if hypot(point.x - tip.x, point.y - tip.y) > 1 {
            signalHost("pointer mismatch")
        } else {
            signalHost("aligned")
        }
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        func circle(_ p: CGPoint, _ r: CGFloat) -> NSBezierPath {
            NSBezierPath(ovalIn: NSRect(x: p.x - r, y: p.y - r, width: 2 * r, height: 2 * r))
        }
        for (index, point) in trail.enumerated() {
            let alpha = CGFloat(index + 1) / 10
            tint.withAlphaComponent(alpha * 0.58).setFill()
            circle(point, 1.8 + alpha * 2.5).fill()
        }
        let t = (now - pulse) / 0.48
        if !reduceMotion && t < 1 {
            let ripple = circle(tip, 5 + 25 * t)
            tint.withAlphaComponent(1 - t).setStroke()
            ripple.lineWidth = 2.5
            ripple.stroke()
        }

        let arrow = NSBezierPath()
        arrow.move(to: tip)
        for (x, y) in [(6.5, -24.0), (11.0, -14.0), (22.0, -11.5)] {
            arrow.line(to: CGPoint(x: tip.x + x, y: tip.y + y))
        }
        arrow.close()
        arrow.lineJoinStyle = .round
        let style: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: 11, weight: .semibold),
            .foregroundColor: NSColor.white,
        ]
        let text = "RoomKit  ·  " + label
        let width = ceil(text.size(withAttributes: style).width) + 23
        let x = tip.x + 17 + width < bounds.width ? tip.x + 17 : tip.x - width - 6
        let y = tip.y < 47 ? tip.y + 15 : tip.y - 39
        let badge = NSRect(x: max(2, x), y: y, width: width, height: 23)
        NSGraphicsContext.saveGraphicsState()
        let shadow = NSShadow()
        shadow.shadowBlurRadius = 5
        shadow.shadowColor = .black.withAlphaComponent(0.26)
        shadow.shadowOffset = NSSize(width: 0, height: -1.5)
        shadow.set()
        NSColor.white.setStroke()
        arrow.lineWidth = 4
        arrow.stroke()
        tint.setFill()
        arrow.fill()
        NSColor(calibratedWhite: 0.11, alpha: 0.96).setFill()
        NSBezierPath(roundedRect: badge, xRadius: 10, yRadius: 10).fill()
        NSGraphicsContext.restoreGraphicsState()
        tint.setFill()
        circle(CGPoint(x: badge.minX + 9, y: badge.midY), 3).fill()
        text.draw(at: NSPoint(x: badge.minX + 16, y: badge.minY + 5), withAttributes: style)
    }
}

final class Controls: NSView {
    let result = NSTextField(labelWithString: "Ready")
    let entry = NSTextField()
    let secret = NSSecureTextField()
    let check = NSButton()
    let pointerTest = CommandLine.arguments.contains("--pointer")
    let order = CommandLine.arguments.contains("--agent") ? "RK-\(Int.random(in: 100000...999999))" : nil
    var presses = 0
    var origin = NSPoint.zero

    var cursor: Companion?
    let protect = NSButton()
    func present(_ cue: Cue) {
        guard let cursor else { return }
        func anchor(_ view: NSView) -> CGPoint {
            CGPoint(x: view.frame.maxX - 24, y: view.frame.midY)
        }
        switch cue.action {
        case "click_element":
            switch cue.name {
            case "Message": cursor.fly(to: anchor(entry), caption: "Focus")
            case "Check result": cursor.fly(to: anchor(check), caption: "Check")
            case "Focus private": cursor.fly(to: anchor(protect), caption: "Focus")
            default: signalHost("unknown control")
            }
        case "type_text": cursor.fly(to: anchor(entry), caption: "Typing")
        case "press_key":
            let secure = secret.currentEditor() != nil
            cursor.fly(to: anchor(secure ? secret : entry), caption: "Key")
        case "set_window_frame":
            cursor.fly(to: CGPoint(x: bounds.maxX - 28, y: 28), caption: "Resize")
        case "click", "scroll", "drag":
            guard let x = cue.x, let y = cue.y, let w = cue.width, let h = cue.height,
                let window, w > 0, h > 0
            else {
                signalHost("missing pixels")
                return
            }
            let point = CGPoint(
                x: (x + 0.5) * window.frame.width / w,
                y: window.frame.height * (1 - (y + 0.5) / h))
            cursor.fly(to: point, caption: cue.action.capitalized)
        case "blocked": cursor.flash("Blocked", color: .systemOrange)
        case "verified": cursor.flash("Verified", color: .systemGreen)
        default: signalHost("unknown cue")
        }
    }

    func prepare() {
        if let order { result.stringValue = "Order " + order }
        result.frame = NSRect(x: 22, y: 234, width: 395, height: 28)
        result.font = .systemFont(ofSize: 18, weight: .medium)
        entry.frame = NSRect(x: 22, y: 190, width: 220, height: 28)
        entry.setAccessibilityLabel("Message")
        secret.frame = NSRect(x: 22, y: 146, width: 220, height: 28)
        secret.setAccessibilityLabel("Private")
        secret.placeholderString = "Protected field"
        check.frame = NSRect(x: 260, y: 188, width: 150, height: 32)
        check.title = "Check result"
        check.bezelStyle = .rounded
        check.target = self
        check.action = #selector(confirm)
        protect.title = "Focus private"
        protect.target = self
        protect.action = #selector(focusPrivate)
        protect.bezelStyle = .rounded
        protect.frame = NSRect(x: 260, y: 144, width: 150, height: 32)
        for view in [result, entry, check] { addSubview(view) }
        let hint = NSTextField(labelWithString: "Test area for clicks, drags and scrolling")
        hint.textColor = .secondaryLabelColor
        hint.frame = NSRect(x: 22, y: 92, width: 395, height: 24)
        if order == nil {
            addSubview(secret)
            addSubview(protect)
        } else {
            entry.frame.origin.y = 148
            entry.placeholderString = "Message"
            check.frame.origin.y = 146
            check.bezelColor = .systemIndigo
            hint.stringValue = "Copy the order number into the message field."
            hint.frame.origin.y = 208
        }
        addSubview(hint)
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard pointerTest, let window else { return }
        let y = window.frame.height * 0.11
        let x = window.frame.width * 0.30
        let area = NSRect(x: 22, y: 6, width: bounds.width - 44, height: 2 * y - 12)
        NSColor.systemIndigo.withAlphaComponent(0.09).setFill()
        NSBezierPath(roundedRect: area, xRadius: 12, yRadius: 12).fill()
        let path = NSBezierPath()
        path.move(to: CGPoint(x: x, y: y))
        path.line(to: CGPoint(x: 2 * x, y: y))
        path.setLineDash([4, 4], count: 2, phase: 0)
        NSColor.systemIndigo.withAlphaComponent(0.65).setStroke()
        path.stroke()
        for cx in [x, 2 * x] {
            let dot = NSBezierPath(ovalIn: NSRect(x: cx - 6, y: y - 6, width: 12, height: 12))
            NSColor.windowBackgroundColor.setFill()
            dot.fill()
            dot.lineWidth = 2
            dot.stroke()
        }
    }

    @objc func focusPrivate() {
        if window?.makeFirstResponder(secret) == true {
            result.stringValue = "Protected focus"
        }
    }

    @objc func confirm() {
        if let order {
            if entry.stringValue == order {
                result.stringValue = "Accepted · " + order
            } else {
                result.stringValue = "Check the order number"
            }
            return
        }
        presses += 1
        result.stringValue = "Checked \(presses) · \(entry.stringValue)"
    }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func scrollWheel(with event: NSEvent) {
        cursor?.checkLanding(event)
        result.stringValue = "Scrolled \(Int(event.deltaY))"
    }
    override func mouseDown(with event: NSEvent) {
        cursor?.checkLanding(event)
        origin = event.locationInWindow
        result.stringValue = "Clicked"
    }
    override func mouseDragged(with event: NSEvent) {
        cursor?.track(event.locationInWindow)
        if result.stringValue != "Dragging" {
            result.stringValue = "Dragging"
            signalHost("dragging")
        }
    }
    override func mouseUp(with event: NSEvent) {
        guard result.stringValue == "Dragging" else { return }
        let end = event.locationInWindow
        cursor?.track(end)
        cursor?.flash(
            end == origin ? "Stopped" : "Dropped", color: end == origin ? .systemOrange : .systemGreen)
        if end == origin {
            result.stringValue = "Released at start"
        } else if end.y == origin.y && abs(end.x - 2 * origin.x) < 1 {
            result.stringValue = "Dropped"
        } else {
            result.stringValue = "Unexpected destination"
        }
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let rect = NSRect(x: 60, y: 70, width: 440, height: 280)
let window = NSWindow(
    contentRect: rect, styleMask: [.titled, .closable, .resizable],
    backing: .buffered, defer: false)
window.animationBehavior = .none
window.title = CommandLine.arguments[1]
window.isReleasedWhenClosed = false
let controls = Controls(frame: NSRect(origin: .zero, size: rect.size))
controls.prepare()
window.contentView = controls
window.initialFirstResponder = controls.entry
window.orderFrontRegardless()
if CommandLine.arguments.contains("--cursor") {
    let panel = NSPanel(
        contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel],
        backing: .buffered, defer: false)
    panel.backgroundColor = .clear
    panel.isOpaque = false
    panel.hasShadow = false
    panel.hidesOnDeactivate = false
    panel.ignoresMouseEvents = true
    panel.setAccessibilityElement(false)
    let cursor = Companion(frame: controls.bounds)
    cursor.setAccessibilityElement(false)
    panel.contentView = cursor
    controls.cursor = cursor
    // A child panel can appear in ScreenCaptureKit's single-window image.
    // Keep a separate sibling just above the form, never above other apps.
    func align() {
        guard window.isVisible && !window.isMiniaturized else {
            panel.orderOut(nil)
            return
        }
        let frame = window.convertToScreen(controls.convert(controls.bounds, to: nil))
        panel.setFrame(frame, display: true)
        panel.order(.above, relativeTo: window.windowNumber)
    }
    align()
    for event in [
        NSWindow.didResizeNotification, NSWindow.didMoveNotification,
        NSWindow.didBecomeKeyNotification, NSWindow.didMiniaturizeNotification,
        NSWindow.didDeminiaturizeNotification,
    ] {
        _ = NotificationCenter.default.addObserver(forName: event, object: window, queue: .main) {
            _ in align()
        }
    }
    _ = NotificationCenter.default.addObserver(
        forName: NSWindow.willCloseNotification, object: window, queue: .main
    ) { _ in app.terminate(nil) }
    DispatchQueue.global().async {
        while let line = readLine() {
            guard let cue = try? JSONDecoder().decode(Cue.self, from: Data(line.utf8)) else {
                signalHost("invalid cue")
                continue
            }
            DispatchQueue.main.async {
                align()
                controls.present(cue)
            }
        }
    }
}

Timer.scheduledTimer(withTimeInterval: 90, repeats: false) { _ in app.terminate(nil) }
DispatchQueue.main.async { signalHost("ready") }
app.run()
