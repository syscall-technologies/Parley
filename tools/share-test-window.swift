// A synthetic window to share in automated runs (Boss's privacy rule: never share real
// windows). Title "Parley share test". A static test pattern by default; `--moving` scrolls
// text and moves a bar at 60 fps (worst case for the encoder); `--fullscreen` covers the
// main display (for the 60 s measurement, so a display share shows only this pattern);
// `--large` is a borderless 2560×1440 pt window (a 5K display's worth of pixels) parked
// almost entirely off-screen, for offline quality checks without covering the screen.
// `--clock` draws the time (HH:MM:SS) top right, redrawn each second, like a menu bar clock
// (a still screen with one small change a second: frozen-share tests).
//   swift tools/share-test-window.swift [--moving] [--clock] [--fullscreen | --large]
import AppKit

let args = CommandLine.arguments
let moving = args.contains("--moving")
let fullscreen = args.contains("--fullscreen")
let large = args.contains("--large")
let clock = args.contains("--clock")
let clockFormat = DateFormatter()
clockFormat.dateFormat = "HH:mm:ss"

final class Pattern: NSView {
    var t = 0.0
    override var isFlipped: Bool { true }
    override func draw(_ dirty: NSRect) {
        NSColor.white.setFill()
        bounds.fill()
        // Colour bars along the top.
        let colors: [NSColor] = [.white, .yellow, .cyan, .green, .magenta, .red, .blue, .black]
        let w = bounds.width / CGFloat(colors.count)
        for (i, c) in colors.enumerated() {
            c.setFill()
            NSRect(x: CGFloat(i) * w, y: 0, width: w + 1, height: 120).fill()
        }
        // Lines of text, like a document or a code editor.
        let font = NSFont.monospacedSystemFont(ofSize: 16, weight: .regular)
        let attrs: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: NSColor.black]
        let offset = moving ? Int(t * 30) : 0
        var y: CGFloat = 140
        var line = offset
        while y < bounds.height {
            let s = String(format: "%05d  fn share_frame(ctx: &mut Encoder, frame: &Frame) -> Result<Packet, Error> { /* test pattern */ }", line)
            (s as NSString).draw(at: NSPoint(x: 24, y: y), withAttributes: attrs)
            y += 22
            line += 1
        }
        if clock {
            let attrs: [NSAttributedString.Key: Any] = [.font: NSFont.monospacedDigitSystemFont(ofSize: 48, weight: .bold), .foregroundColor: NSColor.black]
            (clockFormat.string(from: Date()) as NSString).draw(at: NSPoint(x: bounds.width - 260, y: 130), withAttributes: attrs)
        }
        if moving {
            NSColor.systemRed.setFill()
            let x = (sin(t * 2) * 0.5 + 0.5) * (bounds.width - 200)
            NSRect(x: x, y: 130, width: 200, height: bounds.height - 130).fill()
        }
    }
}

// Keep animating when the window is behind others (App Nap would slow the timer).
let activity = ProcessInfo.processInfo.beginActivity(options: [.userInitiated, .latencyCritical], reason: "share test pattern")
let app = NSApplication.shared
app.setActivationPolicy(.regular)
let screen = NSScreen.main!.frame
let rect = fullscreen ? screen
    : large ? NSRect(x: screen.minX - 2560 + 40, y: screen.minY - 1440 + 40, width: 2560, height: 1440)
    : NSRect(x: 200, y: 200, width: 960, height: 600)
let style: NSWindow.StyleMask = fullscreen || large ? [.borderless] : [.titled, .closable, .resizable]
let window = NSWindow(contentRect: rect, styleMask: style, backing: .buffered, defer: false)
window.title = clock ? "Parley share test (clock)" : "Parley share test"
if fullscreen { window.level = .screenSaver }
let view = Pattern(frame: NSRect(origin: .zero, size: rect.size))
window.contentView = view
window.makeKeyAndOrderFront(nil)
app.activate(ignoringOtherApps: true)
if moving {
    Timer.scheduledTimer(withTimeInterval: 1.0 / 60.0, repeats: true) { _ in
        view.t += 1.0 / 60.0
        view.needsDisplay = true
    }
}
if clock {
    Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { _ in view.needsDisplay = true }
}
app.run()
