import AppKit
import HumKit
import SwiftUI

/// A short line near the bottom of the screen: results of hotkeys, the bar and voice,
/// and progress while the agent works.
@MainActor
final class Toast: ObservableObject {
    enum Style { case info, working, error }

    @Published var text = ""
    @Published var style: Style = .info

    private lazy var panel: NSPanel = {
        let p = makePanel(Self.size, key: false)
        p.hasShadow = false
        p.ignoresMouseEvents = true
        p.contentView = NSHostingView(rootView: ToastView(toast: self))
        return p
    }()
    /// The panel is wider than any toast and clear; the pill is centred in it.
    static let size = NSSize(width: 720, height: 80)
    private var hide: DispatchWorkItem?
    /// Bumped by every show: a fade that finishes after a newer toast leaves that one up.
    private var shown = 0

    /// Builds the panel now, so the first toast doesn't pay for it.
    func prepare() { _ = panel }

    /// Shows `text`; `.working` stays until replaced.
    func show(_ text: String, _ style: Style = .info, seconds: Double = 2) {
        self.text = text
        self.style = style
        hide?.cancel()
        shown += 1
        let mine = shown
        if let screen = activeScreen()?.visibleFrame {
            panel.setFrame(NSRect(x: screen.midX - Self.size.width / 2, y: screen.minY + 56,
                                  width: Self.size.width, height: Self.size.height), display: true)
        }
        panel.alphaValue = 1
        panel.orderFrontRegardless()
        guard style != .working else { return }
        let w = DispatchWorkItem { [weak self] in
            guard let self else { return }
            NSAnimationContext.runAnimationGroup({ $0.duration = 0.2; self.panel.animator().alphaValue = 0 },
                                                 completionHandler: { MainActor.assumeIsolated { if self.shown == mine { self.panel.orderOut(nil) } } })
        }
        hide = w
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: w)
    }

    /// Hides the toast now.
    func dismiss() {
        hide?.cancel()
        shown += 1
        panel.orderOut(nil)
    }
}

private struct ToastView: View {
    @ObservedObject var toast: Toast
    @ObservedObject var s = Settings.shared

    var body: some View {
        let c = s.colors
        HStack(spacing: 10) {
            switch toast.style {
            case .working: ProgressView().controlSize(.small).tint(Color(c.accent))
            case .error: Image(systemName: "exclamationmark.circle.fill").foregroundStyle(Color(c.error))
            case .info: EmptyView()
            }
            Text(toast.text)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(Color(toast.style == .error ? c.error : c.foreground))
                .lineLimit(1)
        }
        .padding(.horizontal, 18)
        .frame(height: 44)
        .frame(maxWidth: 640)
        .fixedSize()
        .background(PanelBackground(colors: c, radius: 22))
        .shadow(color: .black.opacity(0.25), radius: 10, y: 3)
        .frame(width: Toast.size.width, height: Toast.size.height)
        .environment(\.colorScheme, c.dark ? .dark : .light)
    }
}
