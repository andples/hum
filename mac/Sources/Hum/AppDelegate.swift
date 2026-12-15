import AppKit
import Carbon.HIToolbox
import Combine
import HumKit

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    let client = HumClient()
    private(set) var bar: CommandBar!
    private var audioOutput: AudioOutputFollower!
    private(set) var headphones: Headphones!
    private let toast = Toast()
    private let voice = Voice()
    private let hotkeys = Hotkeys()
    private var settingsWindow: SettingsWindow!
    private var statusItem: NSStatusItem!
    private var theme: ThemeFollower?
    private var subs: Set<AnyCancellable> = []
    /// The live `subscribe` request (the daemon pushes player state on it).
    private var subscribed = false
    private var configTimer: Timer?
    private var configStamp: Date?
    private var playing = false
    private var keySpecs: [String: String] = [:]
    private var signalSources: [DispatchSourceSignal] = []
    private let s = Settings.shared

    /// The LaunchAgent that runs `hum daemon` (contrib/launchd).
    nonisolated static let launchdLabel = "com.andples.hum"

    func applicationDidFinishLaunching(_ notification: Notification) {
        if Snapshot.runIfAsked(client: client) { return }
        bar = CommandBar(client: client)
        bar.model.commandDone = { [weak self] message, failed in
            guard let self else { return }
            self.bar.hide()
            // Empty: take down a working toast left by a run that went to the background.
            if message.isEmpty { self.toast.dismiss() } else { self.toast.show(message, failed ? .error : .info, seconds: 1.6) }
        }
        bar.model.background = { [weak self] text, style, seconds in
            self?.toast.show(text, style, seconds: seconds)
        }
        bar.model.foreground = { [weak self] in self?.toast.dismiss() }
        toast.prepare()
        settingsWindow = SettingsWindow(socketPath: client.socketPath)

        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        statusItem.button?.target = self
        statusItem.button?.action = #selector(statusClicked)
        statusItem.button?.sendAction(on: [.leftMouseUp, .rightMouseUp])
        updateIcon()

        hotkeys.onPress = { [weak self] b in self?.hotkeyDown(b) }
        hotkeys.onRelease = { [weak self] b in self?.hotkeyUp(b) }
        DistributedNotificationCenter.default().addObserver(
            forName: NSNotification.Name(kTISNotifySelectedKeyboardInputSourceChanged as String), object: nil, queue: .main
        ) { _ in MainActor.assumeIsolated { (NSApp.delegate as? AppDelegate)?.registerKeys() } }

        voice.onPartial = { [weak self] text in
            guard let self, self.bar.model.listening else { return }
            self.bar.model.text = text
            self.bar.model.caretToken += 1
        }
        voice.onEnded = { [weak self] error in
            guard let self else { return }
            let heard = !self.bar.model.text.trimmingCharacters(in: .whitespaces).isEmpty
            if let error, !heard {
                self.bar.model.voiceFailed(Self.voiceLabel(error), detail: Voice.describe(error))
            } else {
                self.bar.model.endListening()
            }
            self.bar.listeningEnded()
        }
        bar.model.stopListening = { [weak self] in self?.voice.stop() }
        audioOutput = AudioOutputFollower(client: client)
        audioOutput.toast = { [weak self] message in self?.toast.show(message, .info, seconds: 4) }
        headphones = Headphones(client: client)
        audioOutput.onSettings = { [weak self] s in self?.headphones.apply(s) }
        headphones.onChange = { [weak self] _ in self?.updateIcon() }
        headphones.onArrive = { [weak self] in self?.audioOutput.headphonesArrived() }
        headphones.start()
        audioOutput.start()

        client.onConnection = { [weak self] up in
            guard let self else { return }
            self.s.connected = up
            // `subscribe` also runs from `connect`; this covers a reconnect after it gave up.
            if up { self.loadKeys(); self.audioOutput.loadSettings(); self.subscribe() }
        }

        s.$theme.removeDuplicates().sink { [weak self] t in
            DispatchQueue.main.async { self?.followTheme(t == .utheme) }
        }.store(in: &subs)

        connect()
        configStamp = Self.configStamp()
        configTimer = Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { _ in
            MainActor.assumeIsolated { (NSApp.delegate as? AppDelegate)?.checkConfig() }
        }

        for sig in [SIGTERM, SIGINT, SIGHUP] {
            signal(sig, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: sig, queue: .main)
            source.setEventHandler { [weak self] in
                self?.theme?.stop()
                exit(0)
            }
            source.resume()
            signalSources.append(source)
        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        theme?.stop()
        voice.cancel()
    }

    // MARK: - Daemon

    /// `ping`; if the daemon is down, ask launchd for it (or start it), then retry.
    private func connect(attempt: Int = 0) {
        client.send("ping", nil, onEvent: nil) { result in
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                if case .success = result { self.subscribe(); return }
                if attempt == 0 { DispatchQueue.global(qos: .userInitiated).async { Self.startDaemon() } }
                if attempt < 20 {
                    DispatchQueue.main.asyncAfter(deadline: .now() + (attempt < 5 ? 0.3 : 3)) {
                        self.connect(attempt: attempt + 1)
                    }
                } else {
                    self.toast.show("Daemon offline", .error, seconds: 4)
                }
            }
        }
    }

    /// Off the main thread: launchctl can take a while.
    nonisolated private static func startDaemon() {
        let kick = Process()
        kick.executableURL = URL(fileURLWithPath: "/bin/launchctl")
        kick.arguments = ["kickstart", "gui/\(getuid())/\(Self.launchdLabel)"]
        kick.standardOutput = FileHandle.nullDevice
        kick.standardError = FileHandle.nullDevice
        try? kick.run()
        kick.waitUntilExit()
        if kick.terminationStatus == 0 { return }
        // No LaunchAgent: run the daemon ourselves. It outlives the app, like the launchd one would.
        guard let bin = humBinary() else { return }
        let p = Process()
        p.executableURL = URL(fileURLWithPath: bin)
        p.arguments = ["daemon"]
        p.standardOutput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        try? p.run()
    }

    nonisolated static func humBinary() -> String? {
        let home = NSHomeDirectory()
        let path = (ProcessInfo.processInfo.environment["PATH"] ?? "").split(separator: ":").map { "\($0)/hum" }
        return ([home + "/.cargo/bin/hum", "/opt/homebrew/bin/hum", "/usr/local/bin/hum"] + path)
            .first { FileManager.default.isExecutableFile(atPath: $0) }
    }

    // MARK: - Commands

    /// Runs a command or free text and reports in the toast.
    func run(_ input: String) {
        var done = false
        // Only show the spinner if it's slow (agent runs); fixed commands come back first.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) { [weak self] in
            if !done { self?.toast.show("…", .working) }
        }
        client.send("run", ["input": input], onEvent: { [weak self] event in
            guard !done else { return }
            let detail = (event["detail"] as? String) ?? (event["name"] as? String) ?? "…"
            self?.toast.show(detail, .working)
        }) { result in
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                done = true
                switch result {
                case .success(let any):
                    let outcome = try? Decode.value(any, as: Outcome.self)
                    let message = outcome?.message ?? ""
                    if message.isEmpty { self.toast.dismiss() }
                    else { self.toast.show(message, .info, seconds: outcome?.kind == "agent" ? 5 : 1.6) }
                case .failure(let error):
                    self.toast.show("\(error)", .error, seconds: 3)
                }
            }
        }
    }

    private func hotkeyDown(_ b: Hotkeys.Binding) {
        switch b.command {
        case ":bar": bar.toggle()
        case ":voice": toggleVoice()
        case let c where c.hasPrefix(":"): break
        default: run(b.command)
        }
    }

    private func hotkeyUp(_ b: Hotkeys.Binding) {}

    // MARK: - Voice (press to dictate into the bar, Return to send)

    /// The voice key starts dictation into the bar; pressed again, it stops and leaves the
    /// transcript to edit. Return sends, Esc cancels, typing takes over from the microphone.
    private func toggleVoice() {
        if voice.isListening {
            bar.model.endListening()
            bar.listeningEnded()
            return
        }
        Task { @MainActor in
            if let missing = await Voice.authorize() {
                if !bar.isVisible { bar.show() }
                bar.model.voiceFailed("\(missing) not allowed",
                                      detail: "System Settings → Privacy & Security → \(missing): turn on Hum.")
                return
            }
            if bar.isVisible { bar.model.listening = true; bar.model.text = "" } else { bar.show(listening: true) }
            do {
                try voice.start()
            } catch {
                bar.model.voiceFailed("Voice unavailable", detail: "\(error)")
            }
        }
    }

    /// A short label for a recogniser error; the full text goes under Details.
    static func voiceLabel(_ error: Error) -> String {
        let e = error as NSError
        switch (e.domain, e.code) {
        case ("kLSRErrorDomain", 201): return "Dictation is off"
        case ("kAFAssistantErrorDomain", 1110): return "No speech heard"
        case ("kAFAssistantErrorDomain", 1700): return "Speech Recognition not allowed"
        case ("kAFAssistantErrorDomain", 1101), ("kAFAssistantErrorDomain", 1107): return "Dictation unavailable"
        default: return "Voice failed"
        }
    }

    // MARK: - Hotkeys and config

    private func loadKeys() {
        client.send("keys", ["platform": "mac"], onEvent: nil) { result in
            DispatchQueue.main.async { [weak self] in
                guard let self, let obj = (try? result.get()) as? [String: Any],
                      let b = obj["bindings"] as? [String: String] else { return }
                self.keySpecs = b
                self.registerKeys()
            }
        }
    }

    private func registerKeys() {
        let failed = hotkeys.set(keySpecs)
        if !failed.isEmpty {
            toast.show("Hotkey: " + failed.compactMap { KeySpec($0)?.display ?? $0 }.joined(separator: ", "),
                       .error, seconds: 4)
        }
    }

    static func configURL() -> URL {
        let env = ProcessInfo.processInfo.environment
        let dir = env["HUM_CONFIG_DIR"].flatMap { $0.isEmpty ? nil : $0 }
            ?? (env["XDG_CONFIG_HOME"].flatMap { $0.isEmpty ? nil : $0 + "/hum" })
            ?? NSHomeDirectory() + "/.config/hum"
        return URL(fileURLWithPath: dir).appendingPathComponent("config.toml")
    }

    /// Modification time of the config, through symlinks (dotfiles).
    static func configStamp() -> Date? {
        let url = configURL().resolvingSymlinksInPath()
        return (try? FileManager.default.attributesOfItem(atPath: url.path))?[.modificationDate] as? Date
    }

    private func checkConfig() {
        let stamp = Self.configStamp()
        guard stamp != configStamp else { return }
        configStamp = stamp
        reloadConfig()
    }

    @objc func reloadConfig() {
        client.send("reload", nil, onEvent: nil) { result in
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                if case .failure(let e) = result { self.toast.show("\(e)", .error, seconds: 4); return }
                self.loadKeys()
                self.audioOutput.loadSettings()
            }
        }
    }

    // MARK: - Theme

    private func followTheme(_ on: Bool) {
        if on, theme == nil {
            let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0"
            let t = ThemeFollower(app: "hum", version: version)
            t.onChange = { [weak self] p in
                self?.s.palette = p
                self?.updateIcon()
            }
            theme = t
            t.start()
        } else if !on, let t = theme {
            t.stop()
            theme = nil
            s.palette = nil
        }
    }

    // MARK: - Menu bar

    /// One `subscribe` for the app's life: the daemon pushes player state when it changes
    /// (no polling here). Re-subscribes after the connection drops.
    private func subscribe() {
        guard !subscribed else { return }
        subscribed = true
        client.send("subscribe", nil, onEvent: { [weak self] event in
            guard event["type"] as? String == "state" else { return }
            let raw = event["state"]
            let st = raw.flatMap { $0 is NSNull ? nil : try? Decode.value($0, as: PlayerState.self) }
            MainActor.assumeIsolated { self?.apply(st) }
        }) { [weak self] _ in
            // Only ends when the connection does.
            DispatchQueue.main.asyncAfter(deadline: .now() + 2) {
                guard let self else { return }
                self.subscribed = false
                self.connect()
            }
        }
    }

    private func apply(_ st: PlayerState?) {
        // The bar opens on this, instead of on whatever it saw last time.
        bar.model.state = st
        bar.model.stateAt = Date()
        let now = st?.is_playing ?? false
        if now != playing { playing = now; updateIcon() }
    }

    /// Headphones connected to the Mac (`spotify.headphones`): their glyph. Otherwise the note,
    /// or a waveform while playing.
    private func updateIcon() {
        let symbol = headphones?.connected == true ? "headphones" : playing ? "waveform" : "music.note"
        statusItem.button?.image = menuBarIcon(symbol, description: "hum")
    }

    @objc private func statusClicked() {
        if NSApp.currentEvent?.type == .rightMouseUp || NSApp.currentEvent?.modifierFlags.contains(.control) == true {
            let menu = makeMenu()
            statusItem.menu = menu
            statusItem.button?.performClick(nil)
            statusItem.menu = nil
        } else {
            bar.toggle()
        }
    }

    private func makeMenu() -> NSMenu {
        let menu = NSMenu()
        let open = NSMenuItem(title: "Command Bar", action: #selector(openBar), keyEquivalent: "")
        if let spec = keySpecs.first(where: { $0.value == ":bar" })?.key, let k = KeySpec(spec) {
            open.title += "\t" + k.display
        }
        menu.addItem(open)
        menu.addItem(.separator())
        menu.addItem(NSMenuItem(title: "Reload Config", action: #selector(reloadConfig), keyEquivalent: "r"))
        menu.addItem(NSMenuItem(title: "Settings…", action: #selector(openSettings), keyEquivalent: ","))
        menu.addItem(.separator())
        menu.addItem(NSMenuItem(title: "Quit hum", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q"))
        for item in menu.items where item.action != #selector(NSApplication.terminate(_:)) { item.target = self }
        if s.theme == .utheme, let p = s.palette, let fg = p.hex("foreground").flatMap(NSColor.init(hex:)) {
            menu.appearance = NSAppearance(named: p.isDark ? .darkAqua : .aqua)
            for item in menu.items where !item.isSeparatorItem {
                item.attributedTitle = NSAttributedString(string: item.title,
                                                          attributes: [.foregroundColor: fg, .font: NSFont.menuFont(ofSize: 0)])
            }
        }
        return menu
    }

    @objc private func openBar() { bar.show() }
    @objc private func openSettings() { settingsWindow.show() }
}

/// A ~16pt template glyph on a 24pt canvas, like Dockless.
func menuBarIcon(_ symbol: String, description: String) -> NSImage? {
    guard let glyph = NSImage(systemSymbolName: symbol, accessibilityDescription: description) else { return nil }
    let canvas = NSSize(width: 24, height: 24), box: CGFloat = 20
    let s = box / max(glyph.size.width, glyph.size.height, 1)
    let size = NSSize(width: glyph.size.width * s, height: glyph.size.height * s)
    let image = NSImage(size: canvas, flipped: false) { _ in
        glyph.draw(in: NSRect(x: (canvas.width - size.width) / 2, y: (canvas.height - size.height) / 2,
                              width: size.width, height: size.height))
        return true
    }
    image.isTemplate = true
    image.accessibilityDescription = description
    return image
}
