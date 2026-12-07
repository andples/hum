import AppKit
import HumKit
import SwiftUI

/// What the command bar shows. Completions come from the daemon (`complete`), never the agent.
/// With nothing typed it shows the history; a run started here shows its result in place.
@MainActor
final class BarModel: ObservableObject {
    enum Mode { case input, history, result, editor }

    /// A verb's argument being edited in place: a slider or a list (`Completion.param`).
    struct Editor {
        var param: Param
        var value: Double
        let original: Double
        var choice: Int
        var accel = Accelerator()
    }

    /// A run started from the bar (or voice), shown until something new is typed.
    struct Run: Equatable {
        /// Which run this is: two runs of the same text are still different runs.
        var id = UUID()
        var input: String
        var steps: [String] = []
        var message = ""
        var failed = false
        var working = true
        var usage: RunUsage?
        /// A table (`usage`): monospaced.
        var mono = false
        /// An error's full text, behind Tab.
        var detail: String?
        var showDetail = false
        /// It finished while the bar was closed: shown when the bar next opens (within a minute).
        var unseen = false
        var finishedAt: Date?
    }

    @Published var text = "" { didSet { if text != oldValue { textChanged() } } }
    @Published var items: [Completion] = [] { didSet { bump() } }
    @Published var selected: Int?
    @Published var listening = false { didSet { bump() } }
    @Published var history: [HistoryEntry] = [] { didSet { bump() } }
    @Published var historySel: Int? { didSet { bump() } }
    @Published var run: Run? { didSet { bump() } }
    @Published var editor: Editor? { didSet { if (editor == nil) != (oldValue == nil) { bump() } } }
    /// Live slider updates: one in flight, the latest value waits.
    private var liveBusy = false
    private var livePending: Double?
    /// Typed values wait for a pause, so "30" doesn't set 3 first.
    private var typedLive: DispatchWorkItem?
    /// Return or Esc while a live value is in flight: sent once it lands, so it can't be overtaken.
    private var afterLive: (() -> Void)?
    @Published var state: PlayerState?
    @Published var stateAt = Date()
    /// Bumped to move the caret to the end after replacing the text.
    @Published var caretToken = 0
    /// Bumped whenever the bar's height may change.
    @Published var layoutToken = 0
    /// The most the part between the input and the footer may take before it scrolls (set
    /// from the screen when the bar opens).
    var maxBody: CGFloat = 600
    /// The middle is taller than `maxBody`: show it in a scroll view.
    @Published var scrolls = false { didSet { if scrolls != oldValue { bump() } } }

    /// Stops dictation and keeps the transcript (set by the app delegate).
    var stopListening: (() -> Void)?
    /// A fixed command finished: the bar closes and shows `message` as a toast.
    var commandDone: ((String, Bool) -> Void)?
    var close: (() -> Void)?
    /// The bar is closed: a run's progress and result go here (the toast) instead.
    var background: ((String, Toast.Style, Double) -> Void)?
    /// The bar is open; a run carries on when it's closed (Esc, clicking away).
    var isOpen = false
    /// The bar opened on a run that was in the background: take its toast down.
    var foreground: (() -> Void)?

    let client: HumClient
    /// The input the current `items` belong to.
    private var itemsFor = ""
    private var debounce: DispatchWorkItem?
    private var generation = 0
    /// Return was pressed on this text before its completions came back.
    private var enterWhenReady: String?
    static let paramVerbs: Set<String> = ["vol", "volume", "seek", "shuffle", "repeat", "device"]
    static let historyRows = 8

    init(client: HumClient) { self.client = client }

    var mode: Mode {
        if editor != nil { return .editor }
        if listening { return .input }
        let empty = text.trimmingCharacters(in: .whitespaces).isEmpty
        if empty, run != nil { return .result }
        return empty ? .history : .input
    }

    var shownHistory: [HistoryEntry] { Array(history.prefix(Self.historyRows)) }

    private func bump() { layoutToken &+= 1 }

    /// A fresh bar, except that a run still working, or one that finished while the bar was
    /// closed, is shown again.
    func reset() {
        debounce?.cancel()
        text = ""
        items = []
        itemsFor = ""
        selected = nil
        historySel = nil
        enterWhenReady = nil
        if let r = run, r.working || (r.unseen && (r.finishedAt.map { -$0.timeIntervalSinceNow < 60 } ?? false)) {
            run?.unseen = false
        } else {
            run = nil
        }
        editor = nil
        listening = false
        loadHistory()
    }

    func loadHistory() {
        client.send("history", ["limit": 40], onEvent: nil) { result in
            DispatchQueue.main.async { [weak self] in
                guard let self, let any = try? result.get(),
                      let h = try? Decode.value(any, as: [HistoryEntry].self) else { return }
                self.history = h
            }
        }
    }

    private func textChanged() {
        debounce?.cancel()
        bump()
        guard !listening else { return }
        if editor != nil { editorTyped(); return }
        let input = text
        if enterWhenReady != nil, enterWhenReady != input { enterWhenReady = nil }
        if !input.isEmpty { run = nil; historySel = nil }
        if input.trimmingCharacters(in: .whitespaces).isEmpty || input.hasPrefix("?") {
            items = []
            itemsFor = input
            selected = nil
            return
        }
        // A first word alone completes from verbs, skills and aliases: ask at once. Search waits
        // for a pause in typing.
        let local = !input.trimmingCharacters(in: .whitespaces).contains(" ")
        if local { complete(input); return }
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
                if self.enterWhenReady == input {
                    self.enterWhenReady = nil
                    self.enter()
                }
            }
        }
    }

    func move(_ delta: Int) {
        switch mode {
        case .history:
            let n = shownHistory.count
            guard n > 0 else { return }
            historySel = ((historySel ?? (delta > 0 ? -1 : n)) + delta + n) % n
        case .input:
            guard !items.isEmpty else { return }
            selected = ((selected ?? (delta > 0 ? -1 : items.count)) + delta + items.count) % items.count
        case .result:
            break
        case .editor:
            editorStep(delta)
        }
    }

    /// Tab, or a click: take the item's text; run it if it's complete.
    func accept(_ index: Int? = nil, runIfReady: Bool) {
        if mode == .result {
            if run?.detail != nil { run?.showDetail.toggle() }
            return
        }
        if mode == .editor { return }
        if mode == .history {
            guard let i = index ?? historySel, shownHistory.indices.contains(i) else { return }
            if runIfReady { start(shownHistory[i].input) } else { text = shownHistory[i].input; caretToken += 1 }
            return
        }
        // Tab on completions for older text would replace what's typed with a stale item.
        if index == nil, itemsFor != text { return }
        guard let i = index ?? selected ?? (items.isEmpty ? nil : 0), items.indices.contains(i) else { return }
        let item = items[i]
        if runIfReady, let p = item.param {
            openEditor(p)
            return
        }
        if item.run && runIfReady {
            start(item.kind == "agent" ? text : item.replace)
            return
        }
        text = item.replace
        caretToken += 1
    }

    /// Return.
    func enter() {
        if listening { endListening() }
        if mode == .editor { editorCommit(); return }
        if mode == .history { accept(runIfReady: true); return }
        let input = text.trimmingCharacters(in: .whitespaces)
        guard !input.isEmpty else { return }
        // Return beat the completions for a verb that has an editor: wait for them.
        if itemsFor != text, Self.paramVerbs.contains(input.lowercased()) {
            enterWhenReady = text
            debounce?.cancel()
            complete(text)
            return
        }
        // `vol`, `seek`, `shuffle`…: Return edits the argument in place.
        if let i = selected, itemsFor == text, items.indices.contains(i), let p = items[i].param {
            openEditor(p)
            return
        }
        if let i = selected, itemsFor == text, items.indices.contains(i),
           items[i].replace.trimmingCharacters(in: .whitespaces) != input {
            // A completion that only repeats what's typed (`play ` for "play") runs the typed text.
            accept(i, runIfReady: true)
        } else {
            start(input)
        }
    }

    /// Runs `input` and shows the result here. A fixed command closes the bar instead.
    func start(_ input: String) {
        debounce?.cancel()
        let input = input.trimmingCharacters(in: .whitespaces)
        guard !input.isEmpty else { return }
        text = ""
        items = []
        historySel = nil
        let started = Run(input: input)
        let id = started.id
        run = started
        client.send("run", ["input": input], onEvent: { [weak self] event in
            guard let self, self.run?.id == id else { return }
            if let d = (event["detail"] as? String) ?? (event["name"] as? String) {
                self.run?.steps.append(d)
                if !self.isOpen { self.background?(d, .working, 0) }
            }
        }) { result in
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                guard var r = self.run, r.id == id else {
                    // Replaced by something newer in the bar: its result goes to the toast.
                    switch result {
                    case .success(let any):
                        let m = (try? Decode.value(any, as: Outcome.self))?.message ?? ""
                        if !m.isEmpty { self.background?(m, .info, 4) }
                    case .failure(let error):
                        self.background?("\(error)", .error, 4)
                    }
                    self.loadHistory()
                    return
                }
                switch result {
                case .success(let any):
                    let outcome = try? Decode.value(any, as: Outcome.self)
                    let message = outcome?.message ?? ""
                    if outcome?.kind == "command", r.steps.isEmpty {
                        self.run = nil
                        self.commandDone?(message, false)
                        self.loadHistory()
                        return
                    }
                    r.message = message
                    r.usage = outcome?.usage
                    r.mono = outcome?.kind == "report"
                    if !self.isOpen { self.background?(message.isEmpty ? "Done" : message, .info, 6) }
                case .failure(let error):
                    r.detail = (error as? HumClient.Failure)?.detail
                    r.message = "\(error)"
                    r.failed = true
                    if !self.isOpen { self.background?("\(error)", .error, 4) }
                }
                r.working = false
                r.finishedAt = Date()
                r.unseen = !self.isOpen
                self.run = r // one update, one relayout
                self.loadHistory()
            }
        }
    }
}

extension BarModel {
    /// Dictation is over (Return, typing, the voice key again, or the recogniser finished):
    /// the transcript stays in the input to edit or send.
    func endListening() {
        guard listening else { return }
        stopListening?()
        listening = false
        caretToken += 1
        textChanged()
    }

    /// The user typed while dictation was running: stop listening so it doesn't overwrite them.
    func userEditedWhileListening() {
        stopListening?()
        listening = false
    }

    /// Voice couldn't start or failed with nothing heard.
    func voiceFailed(_ label: String, detail: String?) {
        listening = false
        text = ""
        if run?.working == true {
            background?(label, .error, 4) // keep the run that's still going
            return
        }
        run = Run(input: "voice", message: label, failed: true, working: false, detail: detail)
    }

    func openEditor(_ p: Param) {
        debounce?.cancel()
        let v = p.value ?? p.lower
        items = []
        editor = Editor(param: p, value: v, original: v, choice: p.current ?? 0)
        text = ""
    }

    /// Arrows. Ranges speed up while the key repeats; lists wrap.
    func editorStep(_ delta: Int) {
        guard var e = editor else { return }
        if e.param.isRange {
            let m = e.accel.multiplier(at: ProcessInfo.processInfo.systemUptime)
            e.value = e.param.clamp(e.value + Double(delta) * (e.param.step ?? 1) * m)
            editor = e
            text = ""
            sendLive()
        } else if let n = e.param.options?.count, n > 0 {
            e.choice = (e.choice + delta + n) % n
            editor = e
        }
    }

    /// Clicking or dragging on the slider.
    func editorSet(_ v: Double) {
        guard var e = editor, e.param.isRange else { return }
        e.value = e.param.clamp(v)
        editor = e
        text = ""
        sendLive()
    }

    /// Typing: a number (or m:ss) sets a range; letters pick the first matching list item.
    func editorTyped() {
        guard var e = editor else { return }
        let t = text.trimmingCharacters(in: .whitespaces)
        guard !t.isEmpty else { return }
        if e.param.isRange {
            guard let v = e.param.parse(t) else { return }
            e.value = e.param.clamp(v)
            editor = e
            typedLive?.cancel()
            let w = DispatchWorkItem { [weak self] in self?.sendLive() }
            typedLive = w
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.35, execute: w)
        } else if let i = e.param.options?.firstIndex(where: { $0.label.lowercased().hasPrefix(t.lowercased()) }) {
            e.choice = i
            editor = e
        }
    }

    /// Return: run the chosen value as an ordinary command (recorded, toast, bar closes).
    func editorCommit() {
        guard let e = editor else { return }
        let cmd = e.param.isRange ? e.param.command(for: e.value) : e.param.options?[safe: e.choice]?.command
        typedLive?.cancel()
        editor = nil
        text = ""
        guard let cmd else { return }
        if liveBusy {
            livePending = nil
            afterLive = { [weak self] in self?.start(cmd) }
        } else {
            start(cmd)
        }
    }

    /// Esc: put a live value back and return to the input.
    func editorCancel() {
        guard let e = editor else { return }
        typedLive?.cancel()
        editor = nil
        text = ""
        if e.param.live == true, e.value != e.original, let cmd = e.param.command(for: e.original) {
            let restore = { [client] in client.send("run", ["input": cmd, "record": false], onEvent: nil) { _ in } }
            if liveBusy {
                livePending = nil
                afterLive = restore
            } else {
                restore()
            }
        }
    }

    /// Volume follows the slider: absolute values, unrecorded, never more than one in flight.
    private func sendLive() {
        guard let e = editor, e.param.live == true else { return }
        if liveBusy { livePending = e.value; return }
        guard let cmd = e.param.command(for: e.value) else { return }
        liveBusy = true
        client.send("run", ["input": cmd, "record": false], onEvent: nil) { _ in
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.liveBusy = false
                if let after = self.afterLive {
                    self.afterLive = nil
                    after()
                } else if self.livePending != nil {
                    self.livePending = nil
                    self.sendLive()
                }
            }
        }
    }
}

extension Array {
    subscript(safe i: Int) -> Element? { indices.contains(i) ? self[i] : nil }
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
    static let width: CGFloat = 700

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
        // Sol's placement (PanelManager.showWindow): centred, top edge 30% of the visible
        // height above the middle, on the front window's screen.
        guard let screen = frontWindowScreen()?.visibleFrame else { return }
        model.isOpen = true
        model.reset()
        if model.run != nil { model.foreground?() }
        model.listening = listening
        anchorTop = floor(screen.midY + screen.height * 0.3)
        // Input 56, footer 40, rules, and a margin above the Dock.
        model.maxBody = max(120, anchorTop - screen.minY - 24 - 56 - 42)
        relayout(force: true)
        panel.setFrameOrigin(NSPoint(x: floor(screen.midX - Self.width / 2), y: anchorTop - panel.frame.height))
        panel.setIsVisible(true)
        panel.makeKeyAndOrderFront(nil)
        if let field = hosting.firstDescendant(of: NSTextField.self) { panel.makeFirstResponder(field) }
        debugLog("bar show: key \(panel.isKeyWindow)")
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
        panel.setIsVisible(false)
        if model.listening { model.stopListening?() }
        model.listening = false
        // A run keeps going in the daemon; its progress and result move to the toast.
        if model.isOpen, let r = model.run, r.working {
            model.background?(r.steps.last ?? r.input, .working, 0)
        }
        model.isOpen = false
    }

    /// Keeps the top edge still while the list grows and shrinks.
    /// Skipped while hidden (results arriving in the background); `show` forces one.
    func relayout(force: Bool = false) {
        guard force || panel.isVisible else { return }
        BarMiddle.updateScroll(model, colors: Settings.shared.colors)
        hosting.layoutSubtreeIfNeeded()
        let h = hosting.fittingSize.height
        guard abs(h - panel.frame.height) > 0.5 else { return }
        let top = panel.isVisible ? panel.frame.maxY : anchorTop
        debugLog("bar height \(Int(h))")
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

    /// Dictation ended while another app had focus (the bar stays up during dictation, for the
    /// permission prompts): close it now instead of leaving it floating.
    func listeningEnded() {
        if panel.isVisible && !panel.isKeyWindow { hide() }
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
            // Sol: a bare input, no icon. The waveform shows only while listening.
            HStack(spacing: 10) {
                if model.listening {
                    Image(systemName: "waveform")
                        .font(.system(size: 17, weight: .medium))
                        .foregroundStyle(Color(c.accent))
                        .symbolEffect(.variableColor.iterative, isActive: true)
                }
                InputField(model: model, colors: c)
                    .frame(height: 28)
            }
            .padding(.horizontal, 20)
            .frame(height: 56)

            // Everything between the input and the footer scrolls once the bar reaches the
            // bottom of the screen.
            // Everything between the input and the footer scrolls once the bar would run past
            // the bottom of the screen. The hidden copy gives the natural height.
            if model.scrolls {
                ScrollView { BarMiddle(model: model, colors: c) }
                    .frame(height: model.maxBody)
            } else {
                BarMiddle(model: model, colors: c)
            }

            rule(c)
            HStack(spacing: 16) {
                NowPlaying(state: model.state, at: model.stateAt, colors: c)
                ForEach(Array(hints.enumerated()), id: \.offset) { _, h in
                    KeyHint(label: h.0, keys: h.1, primary: h.2, colors: c)
                }
            }
            .padding(.horizontal, 14)
            .padding(.leading, 6)
            .frame(height: 40)
        }
        .frame(width: CommandBar.width)
        .background(PanelBackground(colors: c, radius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous)
            .strokeBorder(Color(c.muted).opacity(0.28), lineWidth: 1))
        .environment(\.colorScheme, c.dark ? .dark : .light)
        .onChange(of: model.layoutToken) { _, _ in DispatchQueue.main.async { (NSApp.delegate as? AppDelegate)?.bar?.relayout() } }
    }

    /// The footer's actions, Sol style: label, keys, and the Return action in the accent colour.
    private var hints: [(String, [String], Bool)] {
        switch model.mode {
        case .input:
            if model.listening { return [("Cancel", ["esc"], false), ("Send", ["↩"], true)] }
            guard !model.text.trimmingCharacters(in: .whitespaces).isEmpty else { return [] }
            let ask = model.selected.map { model.items.indices.contains($0) && model.items[$0].kind == "agent" } ?? true
            return (model.items.isEmpty ? [] : [("Complete", ["⇥"], false)]) + [(ask ? "Ask" : "Run", ["↩"], true)]
        case .history:
            return model.historySel == nil ? [] : [("Edit", ["⇥"], false), ("Run", ["↩"], true)]
        case .result:
            guard let r = model.run else { return [] }
            let details: [(String, [String], Bool)] = r.detail == nil ? [] : [(r.showDetail ? "Hide details" : "Details", ["⇥"], false)]
            return details + [("Close", ["esc"], false)]
        case .editor:
            let range = model.editor?.param.isRange ?? true
            return [(range ? "Adjust" : "Select", range ? ["←", "→"] : ["↑", "↓"], false), ("Set", ["↩"], true)]
        }
    }

    private func rule(_ c: Colors) -> some View {
        Rectangle().fill(Color(c.muted).opacity(0.25)).frame(height: 1)
    }
}

/// Everything between the input and the footer. Measured on its own so the bar knows when
/// to put it in a scroll view (`BarModel.scrolls`).
struct BarMiddle: View {
    @ObservedObject var model: BarModel
    let colors: Colors

    var body: some View {
        let c = colors
        VStack(spacing: 0) {
            switch model.mode {
            case .input:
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
            case .history:
                if !model.history.isEmpty {
                    rule(c)
                    VStack(spacing: 2) {
                        ForEach(Array(model.shownHistory.enumerated()), id: \.offset) { i, e in
                            HistoryRow(entry: e, selected: model.historySel == i, colors: c)
                                .contentShape(Rectangle())
                                .onTapGesture { model.historySel = i }
                        }
                    }
                    .padding(6)
                    if let i = model.historySel, model.shownHistory.indices.contains(i) {
                        let e = model.shownHistory[i]
                        rule(c)
                        Output(steps: e.tools ?? [], message: e.message, failed: e.kind == "error",
                               working: false, usage: e.usage, mono: e.kind == "report", detail: e.detail, colors: c)
                    }
                }
            case .editor:
                if let e = model.editor {
                    rule(c)
                    if e.param.isRange {
                        RangeEditor(editor: e, colors: c) { model.editorSet($0) }
                    } else {
                        ChoiceEditor(editor: e, colors: c) { i in
                            model.editor?.choice = i
                            model.editorCommit()
                        }
                    }
                }
            case .result:
                if let r = model.run {
                    rule(c)
                    HStack(spacing: 8) {
                        Image(systemName: r.mono ? "chart.bar" : "sparkles").font(.system(size: 11)).foregroundStyle(Color(c.accent))
                        Text(r.input).font(.system(size: 12)).foregroundStyle(Color(c.muted)).lineLimit(1)
                        Spacer()
                    }
                    .padding(.horizontal, 18)
                    .padding(.top, 10)
                    Output(steps: r.steps, message: r.message, failed: r.failed, working: r.working,
                           usage: r.usage, mono: r.mono, detail: r.showDetail ? r.detail : nil, colors: c)
                }
            }

        }
        .frame(maxWidth: .infinity)
    }


    private func rule(_ c: Colors) -> some View {
        Rectangle().fill(Color(c.muted).opacity(0.25)).frame(height: 1)
    }

    /// Sets `model.scrolls` from the middle's natural height at the bar's width.
    @MainActor static func updateScroll(_ model: BarModel, colors: Colors) {
        let probe = NSHostingController(rootView: BarMiddle(model: model, colors: colors).frame(width: CommandBar.width))
        let h = probe.sizeThatFits(in: NSSize(width: CommandBar.width, height: 100_000)).height
        let scrolls = h > model.maxBody
        if scrolls != model.scrolls { model.scrolls = scrolls }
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
                .foregroundStyle(Color(selected ? colors.foreground : colors.muted))
                .frame(width: 18)
            Text(item.label)
                .font(.system(size: 15))
                .foregroundStyle(Color(colors.foreground))
                .lineLimit(1)
            Spacer(minLength: 12)
            if let d = item.detail, !d.isEmpty {
                Text(d)
                    .font(.system(size: 13))
                    .foregroundStyle(selected ? Color(colors.foreground).opacity(0.7) : Color(colors.muted))
                    .lineLimit(1)
            }
        }
        .padding(.horizontal, 14)
        .frame(height: 40)
        .background(SelectionPill(selected: selected, colors: colors))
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
        case "skill": "wand.and.stars"
        default: "command"
        }
    }
}

private struct HistoryRow: View {
    let entry: HistoryEntry
    let selected: Bool
    let colors: Colors

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: entry.kind == "agent" ? "sparkles" : entry.kind == "error" ? "exclamationmark.circle" : "command")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Color(entry.kind == "error" ? colors.error : selected ? colors.foreground : colors.muted))
                .frame(width: 18)
            Text(entry.input)
                .font(.system(size: 14))
                .foregroundStyle(Color(colors.foreground))
                .lineLimit(1)
                .layoutPriority(1)
            Text(entry.message)
                .font(.system(size: 12))
                .foregroundStyle(selected ? Color(colors.foreground).opacity(0.7) : Color(colors.muted))
                .lineLimit(1)
            Spacer(minLength: 8)
            Text(ago(entry.at))
                .font(.system(size: 11))
                .monospacedDigit()
                .foregroundStyle(selected ? Color(colors.foreground).opacity(0.7) : Color(colors.muted))
        }
        .padding(.horizontal, 14)
        .frame(height: 40)
        .background(SelectionPill(selected: selected, colors: colors))
    }
}

/// An agent run's steps and its full reply, scrolling past a maximum height.
private struct Output: View {
    let steps: [String]
    let message: String
    let failed: Bool
    let working: Bool
    var usage: RunUsage? = nil
    var mono = false
    /// An error's full text, under its label.
    var detail: String? = nil
    let colors: Colors

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !steps.isEmpty || working {
                VStack(alignment: .leading, spacing: 3) {
                    ForEach(Array(steps.enumerated()), id: \.offset) { i, step in
                        HStack(spacing: 6) {
                            if working && i == steps.count - 1 {
                                ProgressView().controlSize(.mini)
                            } else {
                                Image(systemName: "checkmark").font(.system(size: 9, weight: .semibold))
                            }
                            Text(step).lineLimit(1)
                        }
                    }
                    if working && steps.isEmpty { ProgressView().controlSize(.mini) }
                }
                .font(.system(size: 11))
                .foregroundStyle(Color(colors.muted))
            }
            if !message.isEmpty {
                Text(message)
                    .font(mono ? .system(size: 12.5, design: .monospaced) : .system(size: 14))
                    .foregroundStyle(Color(failed ? colors.error : colors.foreground))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let detail {
                Text(detail)
                    .font(.system(size: 11.5, design: .monospaced))
                    .foregroundStyle(Color(colors.muted))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let usage {
                Text(usage.label)
                    .font(.system(size: 11).monospacedDigit())
                    .foregroundStyle(Color(colors.muted))
            }
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Sol's selected row: a full-width pill in the accent colour, toned into the background.
private struct SelectionPill: View {
    let selected: Bool
    let colors: Colors

    var body: some View {
        RoundedRectangle(cornerRadius: 10, style: .continuous)
            .fill(selected ? Color(colors.pill) : .clear)
    }
}

/// A slider for a range param: the value large, a track to click or drag.
private struct RangeEditor: View {
    let editor: BarModel.Editor
    let colors: Colors
    let set: (Double) -> Void

    var body: some View {
        let p = editor.param
        let span = max(1, p.upper - p.lower)
        let frac = (editor.value - p.lower) / span
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                Spacer()
                Text(p.format(editor.value))
                    .font(.system(size: 30, weight: .semibold).monospacedDigit())
                    .foregroundStyle(Color(colors.foreground))
                if p.format == "time" {
                    Text("/ \(p.format(p.upper))").font(.system(size: 14).monospacedDigit()).foregroundStyle(Color(colors.muted))
                }
            }
            GeometryReader { g in
                ZStack(alignment: .leading) {
                    Capsule().fill(Color(colors.muted).opacity(0.25)).frame(height: 6)
                    Capsule().fill(Color(colors.accent)).frame(width: max(6, g.size.width * frac), height: 6)
                    Circle().fill(Color(colors.foreground))
                        .frame(width: 16, height: 16)
                        .offset(x: (g.size.width - 16) * frac)
                }
                .frame(height: 20)
                .contentShape(Rectangle())
                .gesture(DragGesture(minimumDistance: 0).onChanged { v in
                    let f = min(1, max(0, v.location.x / g.size.width))
                    set(p.lower + f * span)
                })
            }
            .frame(height: 20)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 16)
    }
}

/// A list for a choice param; the current value is ticked.
private struct ChoiceEditor: View {
    let editor: BarModel.Editor
    let colors: Colors
    let pick: (Int) -> Void

    var body: some View {
        VStack(spacing: 2) {
            ForEach(Array((editor.param.options ?? []).enumerated()), id: \.offset) { i, o in
                let selected = i == editor.choice
                HStack(spacing: 10) {
                    Image(systemName: "checkmark")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(Color(colors.foreground))
                        .opacity(i == editor.param.current ? 1 : 0)
                        .frame(width: 18)
                    Text(o.label).font(.system(size: 15)).foregroundStyle(Color(colors.foreground))
                    Spacer()
                }
                .padding(.horizontal, 14)
                .frame(height: 40)
                .background(SelectionPill(selected: selected, colors: colors))
                .contentShape(Rectangle())
                .onTapGesture { pick(i) }
            }
        }
        .padding(6)
    }
}

/// "Run ↩": a label and keycaps, like Sol's footer.
private struct KeyHint: View {
    let label: String
    let keys: [String]
    let primary: Bool
    let colors: Colors

    var body: some View {
        HStack(spacing: 6) {
            Text(label)
                .font(.system(size: 13, weight: primary ? .semibold : .medium))
                .foregroundStyle(Color(primary ? colors.foreground : colors.muted))
            ForEach(keys, id: \.self) { k in
                Text(k)
                    .font(.system(size: k.count > 1 ? 10 : 12, weight: .semibold))
                    .foregroundStyle(Color(colors.foreground))
                    .padding(.horizontal, k.count > 1 ? 5 : 0)
                    .frame(minWidth: 22, minHeight: 22)
                    .background(RoundedRectangle(cornerRadius: 5, style: .continuous)
                        .fill(primary ? Color(colors.pill) : Color(colors.muted).opacity(0.28)))
            }
        }
        .fixedSize()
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
        f.font = .systemFont(ofSize: 20, weight: .regular)
        f.cell?.isScrollable = true
        f.cell?.wraps = false
        f.delegate = context.coordinator
        return f
    }

    func updateNSView(_ f: NSTextField, context: Context) {
        f.textColor = colors.foreground
        f.isEditable = true
        // While editing a param, the field takes a typed value; the param's name is the hint.
        let hint = model.editor?.param.title ?? ""
        if f.placeholderAttributedString?.string != hint {
            f.placeholderAttributedString = NSAttributedString(string: hint, attributes: [
                .foregroundColor: colors.muted, .font: NSFont.systemFont(ofSize: 20)])
        }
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
            if model.listening { model.userEditedWhileListening() }
            model.text = f.stringValue
        }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
            if let e = model.editor {
                let range = e.param.isRange
                switch sel {
                case #selector(NSResponder.moveLeft(_:)): model.editorStep(-1)
                case #selector(NSResponder.moveRight(_:)): model.editorStep(1)
                case #selector(NSResponder.moveUp(_:)): model.editorStep(range ? 1 : -1)
                case #selector(NSResponder.moveDown(_:)): model.editorStep(range ? -1 : 1)
                case #selector(NSResponder.insertNewline(_:)): model.editorCommit()
                case #selector(NSResponder.cancelOperation(_:)): model.editorCancel()
                case #selector(NSResponder.insertTab(_:)): break
                default: return false
                }
                return true
            }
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
