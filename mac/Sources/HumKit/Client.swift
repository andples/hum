import Foundation

/// A connection to `hum daemon` (docs/PROTOCOL.md): newline-delimited JSON over a Unix socket.
/// One long-lived connection; replies are matched by id, so requests run concurrently.
/// The connection is opened lazily and re-opened after the daemon goes away.
public final class HumClient: @unchecked Sendable {
    /// A daemon error: a short label, and the full text when they differ.
    public struct Failure: Error, CustomStringConvertible {
        public let description: String
        public let detail: String?
        public init(_ d: String, detail: String? = nil) { description = d; self.detail = detail }
    }

    public let socketPath: String
    /// Called on the main queue when the connection opens (true) or drops (false).
    public var onConnection: ((Bool) -> Void)?

    private let lock = NSLock()
    private var fd: Int32 = -1
    /// Which connection `fd` is: fd numbers are reused, generations aren't.
    private var conn = 0
    private var nextId = 1
    private var pending: [Int: Pending] = [:]
    private let writeQueue = DispatchQueue(label: "hum.client.write")

    private struct Pending {
        let done: (Result<Any, Error>) -> Void
        let event: (([String: Any]) -> Void)?
    }

    public init(socketPath: String = HumClient.defaultSocketPath()) {
        self.socketPath = socketPath
    }

    /// Same rules as the daemon: $HUM_SOCKET, $XDG_RUNTIME_DIR/hum.sock, else the state dir.
    public static func defaultSocketPath(env: [String: String] = ProcessInfo.processInfo.environment,
                                         home: String = NSHomeDirectory()) -> String {
        if let s = env["HUM_SOCKET"], !s.isEmpty { return s }
        if let r = env["XDG_RUNTIME_DIR"], !r.isEmpty { return r + "/hum.sock" }
        if let s = env["HUM_STATE_DIR"], !s.isEmpty { return s + "/hum.sock" }
        if let x = env["XDG_STATE_HOME"], !x.isEmpty { return x + "/hum/hum.sock" }
        return home + "/.local/state/hum/hum.sock"
    }

    public var isConnected: Bool { lock.withLock { fd >= 0 } }

    /// Sends a request. `onEvent` gets progress events (agent runs) on the main queue.
    public func call(_ method: String, _ params: [String: Any]? = nil,
                     onEvent: (([String: Any]) -> Void)? = nil) async throws -> Any {
        try await withCheckedThrowingContinuation { cont in
            send(method, params, onEvent: onEvent) { cont.resume(with: $0) }
        }
    }

    public func send(_ method: String, _ params: [String: Any]?, onEvent: (([String: Any]) -> Void)?,
                     done: @escaping (Result<Any, Error>) -> Void) {
        writeQueue.async { [self] in
            do {
                var msg: [String: Any] = ["method": method]
                if let params { msg["params"] = params }
                let (sock, c) = try ensureConnected()
                // Registered only if that connection is still the live one; otherwise its
                // disconnect has already run and would never fail this request.
                let id: Int? = lock.withLock {
                    guard conn == c, fd == sock else { return nil }
                    let id = nextId
                    nextId += 1
                    pending[id] = Pending(done: done, event: onEvent)
                    return id
                }
                guard let id else { done(.failure(Failure("disconnected"))); return }
                msg["id"] = id
                guard var data = try? JSONSerialization.data(withJSONObject: msg) else {
                    let p = lock.withLock { pending.removeValue(forKey: id) }
                    p?.done(.failure(Failure("bad request")))
                    return
                }
                data.append(0x0A)
                if !writeAll(sock, data) {
                    let p = lock.withLock { pending.removeValue(forKey: id) }
                    p?.done(.failure(Failure("disconnected")))
                    disconnect(sock, c)
                }
            } catch {
                done(.failure(error))
            }
        }
    }

    /// Closes the connection; pending requests fail.
    public func close() {
        writeQueue.async { [self] in
            let (s, c) = lock.withLock { (fd, conn) }
            if s >= 0 { disconnect(s, c) }
        }
    }

    // MARK: - Socket

    private func ensureConnected() throws -> (Int32, Int) {
        if let live = lock.withLock({ fd >= 0 ? (fd, conn) : nil }) { return live }
        let s = socket(AF_UNIX, SOCK_STREAM, 0)
        guard s >= 0 else { throw Failure("no socket") }
        var one: Int32 = 1
        setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(socketPath.utf8)
        let cap = MemoryLayout.size(ofValue: addr.sun_path)
        guard bytes.count < cap else { Darwin.close(s); throw Failure("socket path too long") }
        withUnsafeMutableBytes(of: &addr.sun_path) { buf in
            for (i, b) in bytes.enumerated() { buf[i] = b }
        }
        let ok = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(s, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) == 0
            }
        }
        guard ok else { Darwin.close(s); throw Failure("daemon offline") }
        let c: Int = lock.withLock { fd = s; conn += 1; return conn }
        let t = Thread { [weak self] in self?.readLoop(s, c) }
        t.name = "hum.client.read"
        t.start()
        DispatchQueue.main.async { self.onConnection?(true) }
        return (s, c)
    }

    private func writeAll(_ s: Int32, _ data: Data) -> Bool {
        data.withUnsafeBytes { buf -> Bool in
            var off = 0
            while off < buf.count {
                let n = write(s, buf.baseAddress! + off, buf.count - off)
                if n < 0 { if errno == EINTR { continue }; return false }
                off += n
            }
            return true
        }
    }

    private func readLoop(_ s: Int32, _ c: Int) {
        var buffer = Data()
        var chunk = [UInt8](repeating: 0, count: 65536)
        while true {
            let n = read(s, &chunk, chunk.count)
            if n < 0 && errno == EINTR { continue }
            if n <= 0 { break }
            buffer.append(chunk, count: n)
            while let nl = buffer.firstIndex(of: 0x0A) {
                let line = buffer[buffer.startIndex..<nl]
                buffer.removeSubrange(buffer.startIndex...nl)
                if !line.isEmpty { handle(Data(line)) }
            }
        }
        disconnect(s, c)
    }

    /// Ends connection `c` only: a reader from an older connection can't close a newer one that
    /// got the same fd number.
    private func disconnect(_ s: Int32, _ c: Int) {
        let failed: [Pending]? = lock.withLock {
            guard fd == s, conn == c else { return nil }
            fd = -1
            let p = Array(pending.values)
            pending.removeAll()
            return p
        }
        guard let failed else { return }
        shutdown(s, SHUT_RDWR)
        Darwin.close(s)
        for p in failed { p.done(.failure(Failure("disconnected"))) }
        DispatchQueue.main.async { self.onConnection?(false) }
    }

    private func handle(_ line: Data) {
        guard let obj = (try? JSONSerialization.jsonObject(with: line)) as? [String: Any],
              let id = (obj["id"] as? NSNumber)?.intValue else { return }
        if let event = obj["event"] as? [String: Any] {
            let cb = lock.withLock { pending[id]?.event }
            if let cb { DispatchQueue.main.async { cb(event) } }
            return
        }
        guard let p = lock.withLock({ pending.removeValue(forKey: id) }) else { return }
        if (obj["ok"] as? Bool) == true {
            p.done(.success(obj["result"] ?? NSNull()))
        } else {
            p.done(.failure(Failure((obj["error"] as? String) ?? "error", detail: obj["detail"] as? String)))
        }
    }
}
