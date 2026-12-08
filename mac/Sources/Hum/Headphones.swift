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
            debugLog("headphones: connected")
            onArrive?()
        }
        set(now)
        guard !now, settings.reconnectHeadphones, !attempting else { return }
        let r = Away.Reconnect(idle: Self.idle(), locked: locked,
                               sinceDisconnect: disconnectedAt.map { Date().timeIntervalSince($0) },
                               sinceAttempt: attemptAt.map { Date().timeIntervalSince($0) }, heldOff: heldOff)
        guard Away.shouldReconnect(r) else { return }
        attemptAt = Date()
        attempting = true
        // Asynchronous: `connectionComplete` is called on the main run loop.
        let status = d.openConnection(self)
        if status != kIOReturnSuccess { attempting = false }
    }

    @objc nonisolated func connectionComplete(_ device: IOBluetoothDevice!, status: IOReturn) {
        MainActor.assumeIsolated {
            attempting = false
            debugLog("headphones: reconnect \(status == kIOReturnSuccess ? "ok" : String(format: "failed 0x%08x", status))")
            tick()
        }
    }

    private func set(_ v: Bool?) {
        guard v != connected else { return }
        connected = v
        debugLog("headphones: \(v.map { $0 ? "connected" : "not connected" } ?? "none configured or paired")")
        onChange?(v)
    }
}
