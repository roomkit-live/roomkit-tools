// Sandbox for the native action example. All changes live in this window.
import AppKit

func signalHost(_ message: String) {
    FileHandle.standardOutput.write(Data((message + "\n").utf8))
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

    let protect = NSButton()

    // Measure delivery independently of the driver's intended coordinates.
    func report(_ event: NSEvent) {
        guard let window, let screen = NSScreen.screens.first else { return }
        let point = window.convertPoint(toScreen: event.locationInWindow)
        signalHost("\(point.x) \(screen.frame.maxY - point.y)")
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
            entry.target = self
            entry.action = #selector(confirm)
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
        report(event)
        result.stringValue = "Scrolled \(Int(event.deltaY))"
    }
    override func mouseDown(with event: NSEvent) {
        report(event)
        origin = event.locationInWindow
        result.stringValue = "Clicked"
    }
    override func mouseDragged(with event: NSEvent) {
        if result.stringValue != "Dragging" {
            result.stringValue = "Dragging"
            signalHost("dragging")
        }
    }
    override func mouseUp(with event: NSEvent) {
        guard result.stringValue == "Dragging" else { return }
        let end = event.locationInWindow
        report(event)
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
Timer.scheduledTimer(withTimeInterval: 90, repeats: false) { _ in app.terminate(nil) }
DispatchQueue.main.async { signalHost("ready") }
app.run()
