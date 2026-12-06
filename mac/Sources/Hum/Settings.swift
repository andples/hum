import AppKit
import HumKit
import ServiceManagement
import SwiftUI

enum ThemeChoice: String, CaseIterable, Identifiable {
    /// Follows utheme live; without utheme it looks like dark.
    case utheme, system, dark, light
    var id: String { rawValue }
    var title: String { self == .utheme ? "utheme" : rawValue.capitalized }
}

/// Preferences in UserDefaults, plus the live utheme palette.
@MainActor
final class Settings: ObservableObject {
    static let shared = Settings()
    private let d = UserDefaults.standard

    @Published var theme: ThemeChoice { didSet { d.set(theme.rawValue, forKey: "theme") } }
    @Published var useSystemAccent: Bool { didSet { d.set(useSystemAccent, forKey: "useSystemAccent") } }
    @Published var accent: NSColor { didSet { d.set(accent.hex, forKey: "accent") } }
    @Published var opacity: Double { didSet { d.set(opacity, forKey: "opacity") } }
    /// While following utheme (and it's installed); never saved.
    @Published var palette: Palette?
    /// Daemon connection, for the settings window.
    @Published var connected = false

    private init() {
        theme = ThemeChoice(rawValue: d.string(forKey: "theme") ?? "") ?? .utheme
        useSystemAccent = d.object(forKey: "useSystemAccent") as? Bool ?? true
        accent = NSColor(hex: d.string(forKey: "accent")) ?? .controlAccentColor
        opacity = d.object(forKey: "opacity") as? Double ?? 0
    }

    /// The colours everything draws with.
    var colors: Colors { Colors(settings: self) }

    func resetAppearance() {
        theme = .utheme
        useSystemAccent = true
        accent = .controlAccentColor
        opacity = 0
    }
}

/// Resolved colours: the utheme palette when following it, else hum's own light/dark.
struct Colors {
    let dark: Bool
    let background: NSColor
    let foreground: NSColor
    let muted: NSColor
    let accent: NSColor
    let selection: NSColor
    let error: NSColor
    /// Opacity of `background` over the blur.
    let tint: Double
    let fromPalette: Bool

    /// The selected row and the primary keycap: accent toned into the background, as Sol does.
    var pill: NSColor { background.blended(withFraction: 0.42, of: accent) ?? accent }

    @MainActor
    init(settings s: Settings) {
        let p = s.theme == .utheme ? s.palette : nil
        func c(_ k: String) -> NSColor? { p?.hex(k).flatMap(NSColor.init(hex:)) }
        switch s.theme {
        case .utheme: dark = p?.isDark ?? true
        case .dark: dark = true
        case .light: dark = false
        case .system: dark = NSApp.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        }
        fromPalette = p != nil
        let ownAccent = s.useSystemAccent ? NSColor.controlAccentColor : s.accent
        background = c("background") ?? (dark ? NSColor(white: 0.11, alpha: 1) : NSColor(white: 0.96, alpha: 1))
        foreground = c("foreground") ?? (dark ? NSColor(white: 1, alpha: 0.9) : NSColor(white: 0, alpha: 0.85))
        muted = c("muted") ?? (dark ? NSColor(white: 1, alpha: 0.45) : NSColor(white: 0, alpha: 0.45))
        accent = c("accent") ?? ownAccent
        selection = c("selection_background") ?? ownAccent.withAlphaComponent(dark ? 0.28 : 0.18)
        error = c("red") ?? .systemRed
        // A palette background has to show, so "Blur" (0) becomes a light frost over the blur.
        tint = p != nil && s.opacity == 0 ? 0.88 : s.opacity
    }

    var appearance: NSAppearance? { NSAppearance(named: dark ? .darkAqua : .aqua) }
}

extension NSColor {
    var hex: String {
        let c = usingColorSpace(.sRGB) ?? self
        return String(format: "#%02X%02X%02X", Int(c.redComponent * 255), Int(c.greenComponent * 255),
                      Int(c.blueComponent * 255))
    }

    convenience init?(hex: String?) {
        guard let hex, hex.hasPrefix("#"), hex.count == 7, let v = Int(hex.dropFirst(), radix: 16) else { return nil }
        self.init(srgbRed: CGFloat((v >> 16) & 0xFF) / 255, green: CGFloat((v >> 8) & 0xFF) / 255,
                  blue: CGFloat(v & 0xFF) / 255, alpha: 1)
    }
}

// MARK: - Settings window

struct SettingsView: View {
    @ObservedObject var s = Settings.shared
    @State private var login = SMAppService.mainApp.status == .enabled
    let socketPath: String

    var body: some View {
        Form {
            Section("Appearance") {
                Picker("Theme", selection: $s.theme) {
                    ForEach(ThemeChoice.allCases) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
                if s.theme == .utheme, let p = s.palette {
                    LabeledContent("utheme", value: p.name)
                } else {
                    Toggle("System accent", isOn: $s.useSystemAccent)
                    if !s.useSystemAccent {
                        ColorPicker("Accent", selection: color($s.accent), supportsOpacity: false)
                    }
                }
                LabeledContent("Opacity") {
                    HStack {
                        Slider(value: $s.opacity, in: 0...1)
                        Text(s.opacity == 0 ? "Blur" : "\(Int((s.opacity * 100).rounded()))%")
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                            .frame(width: 44, alignment: .trailing)
                    }
                }
            }
            Section("Daemon") {
                LabeledContent("Status", value: s.connected ? "Connected" : "Offline")
                LabeledContent("Socket") {
                    Text(socketPath).font(.system(.body, design: .monospaced)).textSelection(.enabled)
                        .lineLimit(1).truncationMode(.head)
                }
            }
            Section {
                Toggle("Launch at login", isOn: $login)
                    .onChange(of: login) { _, on in
                        do {
                            if on { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
                        } catch {
                            login = SMAppService.mainApp.status == .enabled
                        }
                    }
            }
            HStack {
                Spacer()
                Button("Reset Appearance") { s.resetAppearance() }
            }
        }
        .formStyle(.grouped)
        .frame(width: 420)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func color(_ binding: Binding<NSColor>) -> Binding<Color> {
        Binding(get: { Color(nsColor: binding.wrappedValue) }, set: { binding.wrappedValue = NSColor($0) })
    }
}

@MainActor
final class SettingsWindow {
    private var window: NSWindow?
    let socketPath: String

    init(socketPath: String) { self.socketPath = socketPath }

    func show() {
        if window == nil {
            let w = NSWindow(contentViewController: NSHostingController(rootView: SettingsView(socketPath: socketPath)))
            w.title = "hum"
            w.styleMask = [.titled, .closable]
            w.isReleasedWhenClosed = false
            w.center()
            window = w
        }
        NSApp.activate()
        window?.makeKeyAndOrderFront(nil)
    }
}
