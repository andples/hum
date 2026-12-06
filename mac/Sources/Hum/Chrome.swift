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
    p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient]
    p.isReleasedWhenClosed = false
    p.hidesOnDeactivate = false
    p.animationBehavior = .none
    return p
}

/// The screen with the pointer, where panels appear.
func activeScreen() -> NSScreen? {
    let mouse = NSEvent.mouseLocation
    return NSScreen.screens.first { NSMouseInRect(mouse, $0.frame, false) } ?? NSScreen.main
}

/// Appends a line to ~/Library/Logs/hum-app.log (hotkeys, bar focus), for debugging.
func debugLog(_ message: String) {
    let url = URL(fileURLWithPath: NSHomeDirectory() + "/Library/Logs/hum-app.log")
    let line = "\(Date().formatted(.iso8601)) \(message)\n"
    if let h = try? FileHandle(forWritingTo: url) {
        h.seekToEndOfFile()
        h.write(Data(line.utf8))
        try? h.close()
    } else {
        try? Data(line.utf8).write(to: url)
    }
}
