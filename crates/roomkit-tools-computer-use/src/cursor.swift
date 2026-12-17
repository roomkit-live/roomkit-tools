// Host overlay for any NativeDriver window. Input is newline-delimited JSON from Rust.
import AppKit

struct Cue: Decodable {
    let window: Int
    let frame: [Double]
    let point: [Double]?
    let phase: String
    let action: String
    let text: String?
}

private func roundedFont(size: CGFloat, weight: NSFont.Weight) -> NSFont {
    let base = NSFont.systemFont(ofSize: size, weight: weight)
    guard let rounded = base.fontDescriptor.withDesign(.rounded) else { return base }
    return NSFont(descriptor: rounded, size: size) ?? base
}

final class Companion: NSView {
    private static let replyFont = roundedFont(size: 19, weight: .medium)
    private static let badgeFont = roundedFont(size: 11.5, weight: .semibold)
    private static let ink = NSColor(srgbRed: 0.09, green: 0.11, blue: 0.18, alpha: 1)
    private var status: (String, NSColor)?
    private var parkTimer: Timer?
    private var parkPoint: CGPoint?
    private var tip = CGPoint(x: 36, y: 44)
    private var trail: [CGPoint] = []
    private var label = "Ready"
    private var tint = NSColor.systemIndigo
    private var pulse: TimeInterval = 0
    private var caption = ""
    private var revealed = ""
    private var revealTimer: Timer?
    private var dismissTimer: Timer?
    private var complete = false
    private var timer: Timer?
    private var now: TimeInterval { ProcessInfo.processInfo.systemUptime }
    private var reduceMotion: Bool { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }

    func update(_ state: String) {
        let modes: [String: (String, NSColor)] = [
            "connecting": ("Connexion…", .systemGray),
            "idle": ("À l’écoute", .systemTeal),
            "hearing": ("Voix détectée", .systemGreen),
            "transcribing": ("Transcription…", .systemIndigo),
            "completed": ("Terminé", .systemGreen),
            "interrupted": ("Interrompu", .systemOrange),
            "thinking": ("Réflexion…", .systemOrange),
            "speaking": ("Je parle", .systemIndigo),
            "checking": ("Vérification…", .systemOrange),
            "looking": ("Observation", .systemBlue),
            "opening": ("Ouverture", .systemBlue),
            "typing": ("Saisie", .systemBlue),
            "clicking": ("Clic", .systemBlue),
            "double_clicking": ("Double-clic", .systemBlue),
            "scrolling": ("Défilement", .systemBlue),
            "dragging": ("Glisser-déposer", .systemBlue),
            "moving": ("Déplacement", .systemBlue),
            "acting": ("Action en cours", .systemBlue),
            "confirm": ("À confirmer", .systemOrange),
            "blocked": ("Action bloquée", .systemRed),
            "stopped": ("Arrêt", .systemGray),
        ]
        if status == nil {
            // Start on the active display without drawing a trail from the corner.
            tip = CGPoint(x: bounds.midX, y: bounds.midY)
        }
        status = modes[state] ?? modes["idle"]
        needsDisplay = true
    }

    func returnAfterAction(to home: CGPoint) {
        parkTimer?.invalidate()
        parkPoint = home
        parkTimer = Timer.scheduledTimer(withTimeInterval: 1.8, repeats: false) { [weak self] _ in
            guard let self, revealed.isEmpty else { return }
            parkPoint = nil
            fly(to: home, caption: "")
        }
    }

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

    // A drag follows the events posted by the Rust backend.
    func track(_ point: CGPoint) {
        move(to: point)
        label = "Dragging"
        tint = .systemTeal
    }

    // The provider may send a whole sentence at once, or a few characters
    // at a time. Keep the reveal independent of pointer movement and clicks.
    func show(_ text: String, final: Bool) {
        dismissTimer?.invalidate()
        revealTimer?.invalidate()
        // Keep the text still while it is being read, even after a click.
        if text.isEmpty, let home = parkPoint, parkTimer?.isValid != true {
            returnAfterAction(to: home)
        }
        if complete || !text.hasPrefix(revealed) { revealed = "" }
        complete = final
        caption = text
        if text.isEmpty || reduceMotion {
            revealed = text
            finishReveal()
            return
        }
        reveal()
        if revealed != caption {
            revealTimer = Timer.scheduledTimer(withTimeInterval: 1 / 40, repeats: true) {
                [weak self] tick in
                guard let self else {
                    tick.invalidate()
                    return
                }
                reveal()
            }
        }
    }

    private func reveal() {
        let count = revealed.count
        let step = max(1, (caption.count - count) / 80)
        revealed = String(caption.prefix(count + step))
        needsDisplay = true
        if revealed == caption { finishReveal() }
    }

    private func finishReveal() {
        revealTimer?.invalidate()
        needsDisplay = true
        guard complete && !revealed.isEmpty else { return }
        let duration = min(18, max(6, Double(revealed.count) / 15))
        dismissTimer = Timer.scheduledTimer(withTimeInterval: duration, repeats: false) {
            [weak self] _ in self?.show("", final: true)
        }
    }

    private func drawCaption() {
        guard !revealed.isEmpty else { return }
        let inset: CGFloat = 12
        let visible = window?.screen.map {
            $0.visibleFrame.offsetBy(dx: -$0.frame.minX, dy: -$0.frame.minY)
        } ?? bounds
        let area = visible.insetBy(dx: inset, dy: inset)
        let padding: CGFloat = 17
        let maxWidth = min(430, area.width - 2 * padding)
        guard maxWidth > 0 else { return }
        let font = Self.replyFont
        let line = ceil(NSLayoutManager().defaultLineHeight(for: font))
        let style = NSMutableParagraphStyle()
        style.minimumLineHeight = line
        style.maximumLineHeight = line
        let words = NSAttributedString(string: revealed, attributes: [
            .font: font, .foregroundColor: Self.ink, .paragraphStyle: style, .kern: -0.15,
        ])
        let options: NSString.DrawingOptions = [.usesLineFragmentOrigin, .usesFontLeading]
        let size = words.boundingRect(
            with: NSSize(width: maxWidth, height: .greatestFiniteMagnitude),
            options: options)
        let height = max(line, ceil(size.height))
        let width = height > line ? maxWidth : min(maxWidth, ceil(size.width) + 1)
        let shown = min(4 * line, height)
        let pillWidth = width + 2 * padding
        let pillHeight = shown + 20
        let x = max(area.minX, min(tip.x - padding, area.maxX - pillWidth))
        let above = tip.y + (tip.y < 47 ? 48 : 18)
        let y = above + pillHeight <= area.maxY ? above : max(area.minY, tip.y - 51 - pillHeight)
        let pill = NSRect(x: x, y: y, width: pillWidth, height: pillHeight)
        let radius = min(22, pillHeight / 2)
        NSGraphicsContext.saveGraphicsState()
        let shadow = NSShadow()
        shadow.shadowColor = .black.withAlphaComponent(0.22)
        shadow.shadowBlurRadius = 7
        shadow.shadowOffset = NSSize(width: 0, height: -2)
        shadow.set()
        NSColor.white.setFill()
        NSBezierPath(roundedRect: pill, xRadius: radius, yRadius: radius).fill()
        NSGraphicsContext.restoreGraphicsState()
        NSGraphicsContext.saveGraphicsState()
        let viewport = pill.insetBy(dx: padding, dy: 10)
        NSBezierPath(rect: viewport).addClip()
        // Pin the last line to the bottom as longer answers scroll up.
        words.draw(with: NSRect(x: viewport.minX, y: viewport.minY,
                                width: maxWidth, height: height), options: options)
        NSGraphicsContext.restoreGraphicsState()
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        drawCaption()
        let (label, tint) = status ?? (self.label, self.tint)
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
            .font: Self.badgeFont,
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
    func consume(_ event: Cue, screenFrame: NSRect? = nil) {
        switch event.phase {
        case "blocked", "failed": flash("Blocked", color: .systemOrange)
        case "cancelled": flash("Stopped", color: .systemOrange)
        case "verified": flash("Verified", color: .systemGreen)
        default: break
        }
        guard let p = event.point, p.count == 2 else { return }
        let at: CGPoint
        if let screen = screenFrame {
            at = CGPoint(x: p[0] - screen.minX, y: screen.maxY - p[1])
        } else {
            at = CGPoint(x: p[0] - event.frame[0], y: event.frame[3] - p[1] + event.frame[1])
        }
        if event.action == "mouse" {
            timer?.invalidate()
            parkTimer?.invalidate()
            move(to: at)
            if event.phase == "click" { flash("Clic", color: .systemTeal) }
            if event.phase == "double_click" { flash("Double-clic", color: .systemTeal) }
            return
        }
        if event.action == "drag" {
            timer?.invalidate()
            track(at)
            if event.phase == "release" { flash("Released", color: .systemTeal) }
            return
        }
        let labels = [
            "click_element": "Select", "click": "Click", "type_text": "Typing",
            "scroll": "Scroll", "press_key": "Key", "set_window_frame": "Resize",
        ]
        fly(to: at, caption: labels[event.action] ?? "Working")
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let panel = NSPanel(
    contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel],
    backing: .buffered, defer: false)
panel.backgroundColor = .clear
panel.isOpaque = false
panel.hasShadow = false
panel.hidesOnDeactivate = false
panel.ignoresMouseEvents = true
panel.setAccessibilityElement(false)
let companion = Companion(frame: .zero)
companion.setAccessibilityElement(false)
panel.contentView = companion

// Session mode stays above ordinary windows, even before the first tool call.
var persistent = false
var currentScreen: NSScreen?

// WindowServer points have a top-left origin. AppKit's origin is bottom-left.
func present(_ event: Cue) {
    guard event.frame.count == 4, let screen = NSScreen.screens.first else { return }
    if event.phase == "status" { persistent = true }
    if persistent {
        if let pt = event.point, pt.count == 2 {
            let position = CGPoint(x: pt[0], y: screen.frame.maxY - pt[1])
            currentScreen = NSScreen.screens.first { $0.frame.contains(position) }
        }
        let display = currentScreen ?? NSScreen.main ?? screen
        let frame = display.frame
        if panel.frame != frame { panel.setFrame(frame, display: true) }
        panel.level = .statusBar
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        if event.phase == "status" {
            companion.update(event.action)
        } else if event.phase == "caption" {
            companion.show(event.text ?? "", final: event.action == "final")
        } else {
            // Translate the display's AppKit frame to WindowServer desktop points.
            let desktop = NSRect(x: frame.minX, y: screen.frame.maxY - frame.maxY,
                                 width: frame.width, height: frame.height)
            companion.consume(event, screenFrame: desktop)
            if event.point != nil {
                let home = CGPoint(x: display.visibleFrame.maxX - frame.minX - 195,
                                   y: display.visibleFrame.maxY - frame.minY - 23)
                companion.returnAfterAction(to: home)
            }
        }
        panel.orderFrontRegardless()
        return
    }
    let f = event.frame
    let frame = NSRect(x: f[0], y: screen.frame.maxY - f[1] - f[3], width: f[2], height: f[3])
    if frame != panel.frame { panel.setFrame(frame, display: true) }
    panel.order(.above, relativeTo: event.window)
    companion.consume(event)
}

DispatchQueue.global().async {
    while let line = readLine() {
        if let cue = try? JSONDecoder().decode(Cue.self, from: Data(line.utf8)) {
            DispatchQueue.main.async { present(cue) }
        }
    }
    DispatchQueue.main.async { app.terminate(nil) }
}
DispatchQueue.main.async { FileHandle.standardOutput.write(Data("ready\n".utf8)) }
app.run()
