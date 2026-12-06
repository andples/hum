import AppKit
import HumKit
import SwiftUI

/// What the command bar shows. Completions come from the daemon (`complete`), never the agent.
@MainActor
final class BarModel: ObservableObject {
    @Published var text = "" { didSet { if text != oldValue { textChanged() } } }
    @Published var items: [Completion] = []
    @Published var selected: Int?
    @Published var listening = false
    @Published var state: PlayerState?
    @Published var stateAt = Date()
    /// Bumped to move the caret to the end after replacing the text.
    @Published var caretToken = 0

    /// Runs a command; the bar closes first.
    var submit: ((String) -> Void)?
    var close: (() -> Void)?

    let client: HumClient
    /// The input the current `items` belong to.
    private var itemsFor = ""
    private var debounce: DispatchWorkItem?
    private var generation = 0

    init(client: HumClient) { self.client = client }

    func reset() {
        debounce?.cancel()
        text = ""
        items = []
        itemsFor = ""
        selected = nil
        listening = false
    }

    private func textChanged() {
        debounce?.cancel()
        guard !listening else { return }
        let input = text
        if input.trimmingCharacters(in: .whitespaces).isEmpty || input.hasPrefix("?") {
            items = []
            itemsFor = input
            selected = nil
            return
        }
        let w = DispatchWorkItem { [weak self] in self?.complete(input) }
        debounce = w
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12, execute: w)
    }

    private func complete(_ input: String) {
        generation += 1
        let gen = generation
        client.send("complete", ["input": input], onEvent: nil) { result in
            DispatchQueue.main.async { [weak self] in
                guard let self, gen == self.generation, input == self.text else { return }
                let items = (try? result.get()).flatMap { try? Decode.value($0, as: CompletionList.self) }?.items ?? []
                self.items = Array(items.prefix(8))
                self.itemsFor = input
                // The first real completion is ready to go; an agent suggestion is not pre-selected.
                self.selected = self.items.first.map { $0.kind == "agent" ? nil : 0 } ?? nil
            }
        }
    }

    func move(_ delta: Int) {
        guard !items.isEmpty else { return }
        let i = ((selected ?? (delta > 0 ? -1 : items.count)) + delta + items.count) % items.count
        selected = i
    }

    /// Tab, or a click: take the item's text; run it if it's complete.
    func accept(_ index: Int? = nil, runIfReady: Bool) {
        guard let i = index ?? selected ?? (items.isEmpty ? nil : 0), items.indices.contains(i) else { return }
        let item = items[i]
        if item.run && runIfReady {
            submit?(item.kind == "agent" ? text : item.replace)
            return
        }
        text = item.replace
        caretToken += 1
    }

    /// Return.
    func enter() {
        let input = text.trimmingCharacters(in: .whitespaces)
        guard !input.isEmpty else { return }
        if let i = selected, itemsFor == text, items.indices.contains(i),
           items[i].replace.trimmingCharacters(in: .whitespaces) != input {
            // A completion that only repeats what's typed (`play ` for "play") runs the typed text.
            accept(i, runIfReady: true)
        } else {
            submit?(input)
        }
    }
}

private struct CompletionList: Decodable { let items: [Completion] }

/// The command bar panel: centred near the top third of the screen.
@MainActor
final class CommandBar: NSObject, NSWindowDelegate {
    let model: BarModel
    private var panel: NSPanel!
    private var hosting: NSHostingView<BarView>!
    private var poll: Timer?
    private var anchorTop: CGFloat = 0
    static let width: CGFloat = 640

    var isVisible: Bool { panel.isVisible }

    init(client: HumClient) {
        model = BarModel(client: client)
        super.init()
        panel = makePanel(NSSize(width: Self.width, height: 120), key: true)
        panel.hasShadow = true
        panel.delegate = self
        hosting = NSHostingView(rootView: BarView(model: model))
        hosting.sizingOptions = [.intrinsicContentSize]
        panel.contentView = hosting
        model.close = { [weak self] in self?.hide() }
    }

    func toggle() { isVisible ? hide() : show() }

    func show(listening: Bool = false) {
        model.reset()
        model.listening = listening
        guard let screen = activeScreen()?.visibleFrame else { return }
        anchorTop = screen.minY + screen.height * 0.72
        relayout()
        panel.setFrameOrigin(NSPoint(x: screen.midX - Self.width / 2, y: anchorTop - panel.frame.height))
        let front = NSWorkspace.shared.frontmostApplication
        panel.makeKeyAndOrderFront(nil)
        debugLog("bar show: key \(panel.isKeyWindow) active \(NSApp.isActive) front \(front?.localizedName ?? "-") frame \(panel.frame) screen \(panel.screen?.frame ?? .zero) visible \(panel.isVisible) onActiveSpace \(panel.isOnActiveSpace) alpha \(panel.alphaValue) fit \(hosting.fittingSize)")
        if let field = hosting.firstDescendant(of: NSTextField.self) { panel.makeFirstResponder(field) }
        refreshStatus()
        poll?.invalidate()
        poll = Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.refreshStatus() }
        }
    }

    func hide() {
        if panel.isVisible { debugLog("bar hide: key \(panel.isKeyWindow) front \(NSWorkspace.shared.frontmostApplication?.localizedName ?? "-")") }
        poll?.invalidate()
        poll = nil
        panel.orderOut(nil)
        model.listening = false
    }

    /// Keeps the top edge still while the list grows and shrinks.
    func relayout() {
        hosting.layoutSubtreeIfNeeded()
        let h = hosting.fittingSize.height
        guard abs(h - panel.frame.height) > 0.5 else { return }
        let top = panel.isVisible ? panel.frame.maxY : anchorTop
        panel.setFrame(NSRect(x: panel.frame.minX, y: top - h, width: Self.width, height: h), display: true)
    }

    func refreshStatus() {
        model.client.send("status", nil, onEvent: nil) { result in
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                let any = try? result.get()
                self.model.state = any.flatMap { $0 is NSNull ? nil : try? Decode.value($0, as: PlayerState.self) }
                self.model.stateAt = Date()
            }
        }
    }

    func windowDidResignKey(_ notification: Notification) {
        debugLog("bar resigned key, front \(NSWorkspace.shared.frontmostApplication?.localizedName ?? "-")")
        if !model.listening { hide() }
    }
}

// MARK: - Views

struct BarView: View {
    @ObservedObject var model: BarModel
    @ObservedObject var s = Settings.shared

    var body: some View {
        let c = s.colors
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Image(systemName: model.listening ? "waveform" : "magnifyingglass")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(Color(model.listening ? c.accent : c.muted))
                    .symbolEffect(.variableColor.iterative, isActive: model.listening)
                    .frame(width: 22)
                InputField(model: model, colors: c)
                    .frame(height: 30)
            }
            .padding(.horizontal, 18)
            .frame(height: 58)

            if !model.items.isEmpty {
                rule(c)
                VStack(spacing: 2) {
                    ForEach(Array(model.items.enumerated()), id: \.offset) { i, item in
                        Row(item: item, selected: model.selected == i, colors: c)
                            .contentShape(Rectangle())
                            .onTapGesture { model.accept(i, runIfReady: true) }
                    }
                }
                .padding(6)
            }

            rule(c)
            NowPlaying(state: model.state, at: model.stateAt, colors: c)
                .padding(.horizontal, 18)
                .frame(height: 36)
        }
        .frame(width: CommandBar.width)
        .background(PanelBackground(colors: c, radius: 14))
        .environment(\.colorScheme, c.dark ? .dark : .light)
        .onChange(of: model.items) { _, _ in DispatchQueue.main.async { (NSApp.delegate as? AppDelegate)?.bar.relayout() } }
    }

    private func rule(_ c: Colors) -> some View {
        Rectangle().fill(Color(c.muted).opacity(0.25)).frame(height: 1)
    }
}

private struct Row: View {
    let item: Completion
    let selected: Bool
    let colors: Colors

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: Self.glyph(item.kind))
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Color(selected ? colors.accent : colors.muted))
                .frame(width: 18)
            Text(item.label)
                .font(.system(size: 14))
                .foregroundStyle(Color(colors.foreground))
                .lineLimit(1)
            Spacer(minLength: 12)
            if let d = item.detail, !d.isEmpty {
                Text(d)
                    .font(.system(size: 12))
                    .foregroundStyle(Color(colors.muted))
                    .lineLimit(1)
            }
        }
        .padding(.horizontal, 12)
        .frame(height: 32)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous)
            .fill(selected ? Color(colors.selection) : .clear))
    }

    static func glyph(_ kind: String) -> String {
        switch kind {
        case "track": "music.note"
        case "album": "square.stack"
        case "artist": "music.mic"
        case "playlist": "music.note.list"
        case "device": "hifispeaker"
        case "option": "slider.horizontal.3"
        case "alias": "arrow.turn.down.right"
        case "agent": "sparkles"
        default: "command"
        }
    }
}

private struct NowPlaying: View {
    let state: PlayerState?
    let at: Date
    let colors: Colors

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { ctx in
            HStack(spacing: 8) {
                if let st = state, let item = st.item {
                    Image(systemName: st.is_playing ? "play.fill" : "pause.fill")
                        .font(.system(size: 10))
                        .foregroundStyle(Color(colors.accent))
                    Text(item.name).foregroundStyle(Color(colors.foreground)).lineLimit(1)
                    if let a = item.artists { Text(a).foregroundStyle(Color(colors.muted)).lineLimit(1) }
                    Spacer(minLength: 12)
                    if let p = st.progress_s, let d = item.duration_s {
                        let now = st.is_playing ? min(d, p + Int(ctx.date.timeIntervalSince(at))) : p
                        Text("\(clock(now)) / \(clock(d))").monospacedDigit().foregroundStyle(Color(colors.muted))
                    }
                    if let v = st.device?.volume {
                        Image(systemName: "speaker.wave.2.fill").font(.system(size: 10)).foregroundStyle(Color(colors.muted))
                        Text("\(v)").monospacedDigit().foregroundStyle(Color(colors.muted))
                    }
                } else {
                    Image(systemName: "stop.fill").font(.system(size: 10)).foregroundStyle(Color(colors.muted))
                    Spacer()
                }
            }
            .font(.system(size: 12))
        }
    }
}

/// The text field, in AppKit so arrows, Tab, Return and Escape are ours.
private struct InputField: NSViewRepresentable {
    @ObservedObject var model: BarModel
    let colors: Colors

    func makeCoordinator() -> Coordinator { Coordinator(model: model) }

    func makeNSView(context: Context) -> NSTextField {
        let f = NSTextField()
        f.isBordered = false
        f.drawsBackground = false
        f.focusRingType = .none
        f.font = .systemFont(ofSize: 22, weight: .regular)
        f.cell?.isScrollable = true
        f.cell?.wraps = false
        f.delegate = context.coordinator
        return f
    }

    func updateNSView(_ f: NSTextField, context: Context) {
        f.textColor = colors.foreground
        f.isEditable = !model.listening
        if f.stringValue != model.text { f.stringValue = model.text }
        if context.coordinator.caret != model.caretToken {
            context.coordinator.caret = model.caretToken
            f.currentEditor()?.selectedRange = NSRange(location: (f.stringValue as NSString).length, length: 0)
        }
        if let w = f.window, w.isKeyWindow, w.firstResponder !== f.currentEditor() {
            w.makeFirstResponder(f)
            f.currentEditor()?.selectedRange = NSRange(location: (f.stringValue as NSString).length, length: 0)
        }
        // Caret in the accent colour.
        (f.currentEditor() as? NSTextView)?.insertionPointColor = colors.accent
    }

    @MainActor
    final class Coordinator: NSObject, NSTextFieldDelegate {
        let model: BarModel
        var caret = 0
        init(model: BarModel) { self.model = model }

        func controlTextDidChange(_ n: Notification) {
            guard let f = n.object as? NSTextField else { return }
            model.text = f.stringValue
        }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
            switch sel {
            case #selector(NSResponder.moveUp(_:)): model.move(-1)
            case #selector(NSResponder.moveDown(_:)): model.move(1)
            case #selector(NSResponder.insertTab(_:)): model.accept(runIfReady: false)
            case #selector(NSResponder.insertNewline(_:)): model.enter()
            case #selector(NSResponder.cancelOperation(_:)): model.close?()
            default: return false
            }
            return true
        }
    }
}

extension NSView {
    func firstDescendant<T: NSView>(of type: T.Type) -> T? {
        for v in subviews {
            if let t = v as? T { return t }
            if let t = v.firstDescendant(of: type) { return t }
        }
        return nil
    }
}
