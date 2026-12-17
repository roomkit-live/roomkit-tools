// Sandbox for the native action example. All changes live in this window.
import AppKit

final class Controls: NSView {
    let result = NSTextField(labelWithString: "Ready")
    let entry = NSTextField()
    let secret = NSSecureTextField()
    let check = NSButton()
    var presses = 0
    var origin = NSPoint.zero

    func prepare() {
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
        let protect = NSButton(title: "Focus private", target: self, action: #selector(focusPrivate))
        protect.frame = NSRect(x: 260, y: 144, width: 150, height: 32)
        for view in [result, entry, secret, check, protect] { addSubview(view) }
        let hint = NSTextField(labelWithString: "Test area for clicks, drags and scrolling")
        hint.frame = NSRect(x: 22, y: 92, width: 395, height: 24)
        addSubview(hint)
    }

    @objc func focusPrivate() {
        if window?.makeFirstResponder(secret) == true {
            result.stringValue = "Protected focus"
        }
    }

    @objc func confirm() {
        presses += 1
        result.stringValue = "Checked \(presses) · \(entry.stringValue)"
    }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func scrollWheel(with event: NSEvent) { result.stringValue = "Scrolled \(Int(event.deltaY))" }
    override func mouseDown(with event: NSEvent) {
        origin = event.locationInWindow
        result.stringValue = "Clicked"
    }
    override func mouseDragged(with event: NSEvent) {
        if result.stringValue != "Dragging" {
            result.stringValue = "Dragging"
            FileHandle.standardOutput.write(Data("dragging\n".utf8))
        }
    }
    override func mouseUp(with event: NSEvent) {
        guard result.stringValue == "Dragging" else { return }
        let end = event.locationInWindow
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
let window = NSWindow(contentRect: rect, styleMask: [.titled, .closable, .resizable],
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
DispatchQueue.main.async { FileHandle.standardOutput.write(Data("ready\n".utf8)) }
app.run()
