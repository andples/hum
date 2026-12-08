import AppKit
import CoreGraphics
import Foundation
import HumKit
import IOBluetooth

/// The user's Bluetooth headphones (`spotify.headphones`): whether they're connected to this Mac
/// (the menu bar icon), and, while someone is at the Mac, connecting them when they stayed with
/// the phone (`spotify.reconnect_headphones`). Decisions are in `Away` (HumKit).
@MainActor
final class Headphones: NSObject {
    /// Connected or not; nil when no headphones are configured or paired.
    private(set) var connected: Bool?
    /// Called when `connected` changes.
    var onChange: ((Bool?) -> Void)?
    /// Called when they connect to the Mac (not at start).
    var onArrive: (() -> Void)?
    private var settings = Away.Settings()
    private var timer: Timer?
    private var locked = false
    private var disconnectedAt: Date?
    private var attemptAt: Date?
    private var attempting = false
    private var heldOff = false
    private let client: HumClient
    /// Last `make_room` (asked at most every 5 minutes), and whether the attempt in progress
    /// follows a pause it made.
    private var roomAskedAt: Date?
    private var afterRoom = false

    init(client: HumClient) { self.client = client }

    func start() {
        let dnc = DistributedNotificationCenter.default()
        dnc.addObserver(forName: .init("com.apple.screenIsLocked"), object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.locked = true }
        }
        dnc.addObserver(forName: .init("com.apple.screenIsUnlocked"), object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.locked = false; self?.heldOff = false; self?.tick() }
        }
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didWakeNotification, object: nil,
                                                          queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.heldOff = false; self?.tick() }
        }
        // Reading isConnected is local and cheap: a 2 s check is simpler than IOBluetooth's
        // per-device notifications and catches every way of connecting.
        timer = Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { _ in
            MainActor.assumeIsolated { (NSApp.delegate as? AppDelegate)?.headphones.tick() }
        }
    }

    func apply(_ s: Away.Settings) {
        settings = s
        tick()
    }

    private func device() -> IOBluetoothDevice? {
        let want = settings.headphones.lowercased()
        guard !want.isEmpty else { return nil }
        let paired = IOBluetoothDevice.pairedDevices() as? [IOBluetoothDevice] ?? []
        return paired.first { ($0.name ?? "").lowercased().contains(want) }
    }

    /// Seconds since the last keyboard, mouse or trackpad input.
    static func idle() -> Double {
        CGEventSource.secondsSinceLastEventType(.combinedSessionState, eventType: CGEventType(rawValue: ~0)!)
    }

    func tick() {
        guard let d = device() else { set(nil); return }
        let now = d.isConnected()
        if connected == true, !now {
            disconnectedAt = Date()
            heldOff = Away.deliberate(idleAtDisconnect: Self.idle())
            debugLog("headphones: disconnected\(heldOff ? " (on purpose: not reconnecting)" : "")")
        }
        if connected == false, now {
            heldOff = false
            roomAskedAt = nil
            debugLog("headphones: connected")
            onArrive?()
        }
        set(now)
        guard !now, settings.reconnectHeadphones, !attempting else { return }
        let r = Away.Reconnect(idle: Self.idle(), locked: locked,
                               sinceDisconnect: disconnectedAt.map { Date().timeIntervalSince($0) },
                               sinceAttempt: attemptAt.map { Date().timeIntervalSince($0) }, heldOff: heldOff)
        guard Away.shouldReconnect(r) else { return }
        attempt(d)
    }

    private func attempt(_ d: IOBluetoothDevice) {
        attemptAt = Date()
        attempting = true
        // Asynchronous: `connectionComplete` is called on the main run loop.
        let status = d.openConnection(self)
        if status != kIOReturnSuccess { finished(ok: false) }
    }

    @objc nonisolated func connectionComplete(_ device: IOBluetoothDevice!, status: IOReturn) {
        MainActor.assumeIsolated {
            debugLog("headphones: reconnect \(status == kIOReturnSuccess ? "ok" : String(format: "failed 0x%08x", status))")
            finished(ok: status == kIOReturnSuccess)
        }
    }

    /// The headphones refuse the Mac while the phone streams to them. If the phone is playing
    /// what walking away took, the daemon pauses it (`make_room`) and the Mac tries again; if
    /// that fails too, the phone resumes (`give_back_room`).
    private func finished(ok: Bool) {
        attempting = false
        let wasAfterRoom = afterRoom
        afterRoom = false
        if ok { tick(); return }
        if wasAfterRoom {
            Task { _ = try? await client.call("give_back_room"); debugLog("headphones: still refused; phone resumed") }
            return
        }
        guard roomAskedAt.map({ Date().timeIntervalSince($0) >= 300 }) ?? true else { return }
        roomAskedAt = Date()
        Task {
            let r = (try? await client.call("make_room")) as? [String: Any]
            guard r?["paused"] as? Bool == true else { return }
            debugLog("headphones: paused the phone to make room")
            try? await Task.sleep(for: .seconds(1.5))
            guard let d = device(), !d.isConnected(), !attempting else { return }
            afterRoom = true
            attempt(d)
        }
    }

    private func set(_ v: Bool?) {
        guard v != connected else { return }
        connected = v
        debugLog("headphones: \(v.map { $0 ? "connected" : "not connected" } ?? "none configured or paired")")
        onChange?(v)
    }
}
