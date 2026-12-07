import AppKit
import SwiftUI

/// The command bar's panel, set up like Sol's: titled (title bar hidden) and non-activating,
/// so it takes the keyboard without making hum the active app. AeroSpace sees no app
/// switch and leaves focus alone.
final class KeyPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
}

/// The shared look of hum's panels: blur, a tint of the theme background, rounded corners.
struct PanelBackground: NSViewRepresentable {
    let colors: Colors
    let radius: CGFloat

    func makeNSView(context: Context) -> NSVisualEffectView {
        let v = NSVisualEffectView()
        v.blendingMode = .behindWindow
        v.state = .active
        v.wantsLayer = true
        let tint = CALayer()
        tint.name = "tint"
        tint.autoresizingMask = [.layerWidthSizable, .layerHeightSizable]
        v.layer?.addSublayer(tint)
        return v
    }

    func updateNSView(_ v: NSVisualEffectView, context: Context) {
        v.appearance = colors.appearance
        v.material = colors.dark ? .hudWindow : .popover
        v.layer?.cornerRadius = radius
        v.layer?.cornerCurve = .continuous
        v.layer?.masksToBounds = true
        if let tint = v.layer?.sublayers?.first(where: { $0.name == "tint" }) {
            tint.frame = v.bounds
            tint.backgroundColor = colors.background.cgColor
            tint.opacity = Float(colors.tint)
        }
    }
}

extension Color {
    init(_ ns: NSColor) { self.init(nsColor: ns) }
}

func makePanel(_ size: NSSize, key: Bool) -> NSPanel {
    let p: NSPanel = key
        ? KeyPanel(contentRect: NSRect(origin: .zero, size: size),
                   styleMask: [.titled, .fullSizeContentView, .nonactivatingPanel],
                   backing: .buffered, defer: false)
        : NSPanel(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless, .nonactivatingPanel],
                  backing: .buffered, defer: false)
    if key {
        p.titleVisibility = .hidden
        p.titlebarAppearsTransparent = true
        for b in [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton] {
            p.standardWindowButton(b)?.isHidden = true
        }
    }
    p.isOpaque = false
    p.backgroundColor = .clear
    p.hasShadow = true
    p.level = .floating
    p.isReleasedWhenClosed = false
    p.hidesOnDeactivate = false
    if key {
        // As Sol's Panel: AppKit's own show/hide animation for a titled panel.
        p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        p.animationBehavior = .default
    } else {
        p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient]
        p.animationBehavior = .none
    }
    return p
}

/// The screen of the frontmost app's front window, as Sol picks it; else the pointer's.
/// Reads window bounds from the window server, which needs no Accessibility permission.
func frontWindowScreen() -> NSScreen? {
    guard let pid = NSWorkspace.shared.frontmostApplication?.processIdentifier,
          let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] else { return activeScreen() }
    for w in list where (w[kCGWindowOwnerPID as String] as? pid_t) == pid && (w[kCGWindowLayer as String] as? Int) == 0 {
        guard let b = w[kCGWindowBounds as String] as? [String: CGFloat],
              let x = b["X"], let y = b["Y"], let width = b["Width"], let height = b["Height"] else { continue }
        // Window-server coordinates run down from the top of the main screen.
        let top = NSScreen.screens.first?.frame.maxY ?? 0
        let mid = NSPoint(x: x + width / 2, y: top - (y + height / 2))
        if let s = NSScreen.screens.first(where: { NSMouseInRect(mid, $0.frame, false) }) { return s }
    }
    return activeScreen()
}

/// The screen with the pointer, where panels appear.
func activeScreen() -> NSScreen? {
    let mouse = NSEvent.mouseLocation
    return NSScreen.screens.first { NSMouseInRect(mouse, $0.frame, false) } ?? NSScreen.main
}

/// Appends a line to ~/Library/Logs/hum-app.log (hotkeys, bar focus), for debugging.
/// Off the main thread, one open handle, millisecond timestamps (so latency can be read off
/// the log).
private let logQueue = DispatchQueue(label: "hum.log", qos: .utility)
nonisolated(unsafe) private var logHandle: FileHandle?
private let logStamp: Date.ISO8601FormatStyle = .iso8601.time(includingFractionalSeconds: true)

func debugLog(_ message: String) {
    let now = Date()
    logQueue.async {
        let url = URL(fileURLWithPath: NSHomeDirectory() + "/Library/Logs/hum-app.log")
        if logHandle == nil {
            if !FileManager.default.fileExists(atPath: url.path) { FileManager.default.createFile(atPath: url.path, contents: nil) }
            logHandle = try? FileHandle(forWritingTo: url)
            _ = try? logHandle?.seekToEnd()
        }
        let line = "\(now.formatted(.iso8601.year().month().day().dateSeparator(.dash))) \(now.formatted(logStamp)) \(message)\n"
        logHandle?.write(Data(line.utf8))
    }
}
