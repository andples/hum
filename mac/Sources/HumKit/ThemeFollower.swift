import Foundation

/// `mix(a, b, t)` from utheme's client protocol: per channel round(a·(1−t) + b·t), half up.
public func mix(_ a: String, _ b: String, _ t: Double) -> String? {
    func rgb(_ h: String) -> [Int]? {
        guard h.hasPrefix("#"), h.count == 7, let v = Int(h.dropFirst(), radix: 16) else { return nil }
        return [(v >> 16) & 0xFF, (v >> 8) & 0xFF, v & 0xFF]
    }
    guard let x = rgb(a), let y = rgb(b) else { return nil }
    let c = zip(x, y).map { Int((Double($0) * (1 - t) + Double($1) * t + 0.5).rounded(.down)) }
    return String(format: "#%02x%02x%02x", c[0], c[1], c[2])
}

/// A utheme palette, as read from the active generation.
public struct Palette: Sendable {
    public let values: [String: String]
    public let mode: String
    public let name: String
    public let generation: String

    public init(values: [String: String], mode: String, name: String, generation: String) {
        self.values = values; self.mode = mode; self.name = name; self.generation = generation
    }

    public var isDark: Bool { mode == "dark" }
    public func hex(_ key: String) -> String? { values[key] }
}

/// Follows utheme live, per its client protocol v1 (utheme/docs/CLIENT-PROTOCOL.md):
/// read palette.json from the resolved `current`, notice switches within a second, and
/// report what's on screen with a heartbeat file. hum never writes anywhere else in utheme.
/// Same code as Leap, Peek and Dockless.
public final class ThemeFollower {
    /// nil means "no utheme": use hum's own colors.
    public var onChange: ((Palette?) -> Void)?

    private let app: String
    private let version: String
    private let dataDir: URL
    private let current: URL
    private let clientsDir: URL
    private var lastTarget: String?? = .none   // .none = never checked
    private var applied: String?
    private var timer: Timer?
    private var source: DispatchSourceFileSystemObject?
    private var pending: DispatchWorkItem?

    /// The keys hum draws with (see Theme.swift).
    public static let needs = ["background", "foreground", "accent", "muted", "selection_background", "red"]

    public init(app: String, version: String) {
        self.app = app
        self.version = version
        let env = ProcessInfo.processInfo.environment["UTHEME_HOME"]
        let root = (env?.isEmpty == false) ? URL(fileURLWithPath: env!) : FileManager.default.homeDirectoryForCurrentUser
        dataDir = root.appendingPathComponent(".local/share/utheme", isDirectory: true)
        current = dataDir.appendingPathComponent("current")
        clientsDir = root.appendingPathComponent(".local/state/utheme/clients", isDirectory: true)
    }

    private var heartbeat: URL { clientsDir.appendingPathComponent("\(app)-\(getpid()).json") }

    public func start() {
        check()
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in self?.check() }
    }

    public func stop() {
        timer?.invalidate()
        timer = nil
        pending?.cancel()
        source?.cancel()
        source = nil
        lastTarget = .none
        applied = nil
        removeHeartbeat()
    }

    private func watch() {
        guard source == nil else { return }
        let fd = Darwin.open(dataDir.path, O_EVTONLY)
        guard fd >= 0 else { return }
        let s = DispatchSource.makeFileSystemObjectSource(fileDescriptor: fd, eventMask: [.write, .rename, .delete],
                                                          queue: .main)
        s.setEventHandler { [weak self, weak s] in
            guard let self else { return }
            if let s, !s.data.intersection([.rename, .delete]).isEmpty {
                s.cancel()
                self.source = nil   // the folder itself went away; the 1 s poll re-watches
            }
            self.check()
        }
        s.setCancelHandler { Darwin.close(fd) }
        s.resume()
        source = s
    }

    private func resolvedTarget() -> String? {
        guard let p = realpath(current.path, nil) else { return nil }
        defer { free(p) }
        return String(cString: p)
    }

    private func check() {
        watch()
        let target = resolvedTarget()
        if case .some(let last) = lastTarget, last == target { return }
        lastTarget = .some(target)
        pending?.cancel()
        let w = DispatchWorkItem { [weak self] in self?.load(target) }
        pending = w
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05, execute: w)
    }

    private func load(_ target: String?) {
        guard let target else {
            // utheme not installed, or uninstalled: our own colors, no heartbeat.
            removeHeartbeat()
            applied = nil
            onChange?(nil)
            return
        }
        let dir = URL(fileURLWithPath: target, isDirectory: true)
        do {
            let raw = try JSONSerialization.jsonObject(with: Data(contentsOf: dir.appendingPathComponent("palette.json")))
            guard let obj = raw as? [String: Any] else { throw Failure("palette.json unreadable") }
            var values: [String: String] = [:]
            for (k, v) in obj { if let s = v as? String { values[k] = s.lowercased() } }
            for k in Self.needs where !(values[k]?.hasPrefix("#") ?? false) {
                throw Failure("palette.json has no \(k)")
            }
            let meta = (try? JSONSerialization.jsonObject(with: Data(contentsOf: dir.appendingPathComponent("theme.json"))))
                as? [String: Any] ?? [:]
            let generation = (meta["generation"] as? String) ?? dir.lastPathComponent
            let mode = (meta["mode"] as? String) ?? values["mode"] ?? "dark"
            let name = (meta["name"] as? String) ?? (meta["id"] as? String) ?? generation
            applied = generation
            onChange?(Palette(values: values, mode: mode, name: name, generation: generation))
            writeHeartbeat(error: nil)
        } catch {
            // Keep the colors we have (or fall back if we never had any).
            if applied == nil { onChange?(nil) }
            writeHeartbeat(error: (error as? Failure)?.message ?? "palette.json unreadable")
        }
    }

    private func writeHeartbeat(error: String?) {
        var obj: [String: Any] = ["protocol": 1, "app": app, "version": version, "pid": Int(getpid()),
                                  "generation": applied ?? NSNull()]
        if let error { obj["error"] = error }
        guard let data = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]) else { return }
        try? FileManager.default.createDirectory(at: clientsDir, withIntermediateDirectories: true)
        let tmp = clientsDir.appendingPathComponent(heartbeat.lastPathComponent + ".tmp")
        do {
            try data.write(to: tmp)
            Darwin.rename(tmp.path, heartbeat.path)
        } catch {}
    }

    private func removeHeartbeat() {
        try? FileManager.default.removeItem(at: heartbeat)
    }

    private struct Failure: Error {
        let message: String
        init(_ m: String) { message = m }
    }
}
