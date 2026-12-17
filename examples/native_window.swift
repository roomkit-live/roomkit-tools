// Only the optional sample window is Swift. The observer uses the Rust backend.
import AppKit

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let window = NSWindow(contentRect: NSRect(x: 60, y: 70, width: 340, height: 185),
                      styleMask: [.titled, .closable], backing: .buffered, defer: false)
// Keep the accessibility frame and the onscreen frame aligned from first display.
window.animationBehavior = .none
window.title = CommandLine.arguments[1]
window.isReleasedWhenClosed = false
let display = NSTextField(labelWithString: "6 × 7 = 42")
display.font = .monospacedDigitSystemFont(ofSize: 26, weight: .medium)
display.frame = NSRect(x: 20, y: 125, width: 300, height: 40)
window.contentView?.addSubview(display)
let secret = NSSecureTextField(frame: NSRect(x: 20, y: 76, width: 245, height: 28))
secret.stringValue = "fixture-secret"
secret.setAccessibilityLabel("fixture-hidden-label")
window.contentView?.addSubview(secret)
let button = NSButton(title: "Check result", target: nil, action: nil)
button.frame = NSRect(x: 20, y: 24, width: 170, height: 30)
window.contentView?.addSubview(button)
window.orderFrontRegardless()
Timer.scheduledTimer(withTimeInterval: 90, repeats: false) { _ in app.terminate(nil) }
DispatchQueue.main.async { FileHandle.standardOutput.write(Data("ready\n".utf8)) }
app.run()
