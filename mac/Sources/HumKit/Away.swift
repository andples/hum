import CoreAudio
import Foundation

/// Walking away from the Mac (docs/PROTOCOL.md, "Walking away"). Pure decisions, so they can be
/// tested; `AudioOutputFollower` in the app does the I/O.
public enum Away {
    /// What a change of the default output means.
    public enum OutputChange: Equatable {
        /// Headphones (or a wireless speaker) went away: pause hum's player at once, hand over,
        /// and never resume on the new output.
        case headphonesLeft
        /// Any other change: restart the player on the new output, resuming as before.
        case follow
    }

    /// Bluetooth, Bluetooth LE and AirPlay outputs: the ones that leave when you walk away.
    public static func isWireless(_ transport: UInt32) -> Bool {
        transport == kAudioDeviceTransportTypeBluetooth
            || transport == kAudioDeviceTransportTypeBluetoothLE
            || transport == kAudioDeviceTransportTypeAirPlay
    }

    /// `oldTransport`: the transport type of the output that was the default before the change,
    /// read while it was still there. `setting`: `spotify.headphones_left`.
    public static func onOutputChange(oldTransport: UInt32, setting: String) -> OutputChange {
        setting != "follow" && isWireless(oldTransport) ? .headphonesLeft : .follow
    }

    /// Settings the app reads from the daemon's `config`.
    public struct Settings: Equatable {
        public var player = "hum"
        public var headphonesLeft = "pause"
        public var awayOn: Set<String> = ["headphones", "sleep"]
        public var returnOnUnlock = false
        /// `spotify.headphones`: part of the Bluetooth name; empty turns the indicator off.
        public var headphones = ""
        public var reconnectHeadphones = true

        public init() {}

        public init(config: [String: Any]) {
            let sp = config["spotify"] as? [String: Any] ?? [:]
            if let d = sp["device"] as? String, !d.isEmpty { player = d }
            if let h = sp["headphones_left"] as? String { headphonesLeft = h }
            if let a = sp["away_on"] as? [String] { awayOn = Set(a) }
            returnOnUnlock = sp["return_on_unlock"] as? Bool ?? false
            headphones = sp["headphones"] as? String ?? ""
            reconnectHeadphones = sp["reconnect_headphones"] as? Bool ?? true
        }

        /// `name` is hum's player. `spotify.device` is part of the device's name in any case, as
        /// in the daemon.
        public func isPlayer(_ name: String?) -> Bool {
            name?.lowercased().contains(player.lowercased()) ?? false
        }

        /// A lock or sleep (`trigger`) counts as walking away.
        public func handsOff(on trigger: String) -> Bool { awayOn.contains(trigger) }
    }

    /// Headphones paired with the Mac but not connected to it.
    public struct Reconnect: Equatable {
        /// Seconds since the last keyboard or mouse input.
        public var idle: Double
        public var locked: Bool
        /// Seconds since they disconnected (nil: not seen connected since the app started).
        public var sinceDisconnect: Double?
        /// Seconds since the last attempt (nil: none yet).
        public var sinceAttempt: Double?
        /// Disconnected on purpose (input right before it): wait until they connect again,
        /// or the Mac is unlocked or wakes.
        public var heldOff: Bool

        public init(idle: Double, locked: Bool, sinceDisconnect: Double?, sinceAttempt: Double?, heldOff: Bool) {
            self.idle = idle; self.locked = locked; self.sinceDisconnect = sinceDisconnect
            self.sinceAttempt = sinceAttempt; self.heldOff = heldOff
        }
    }

    /// Someone is at the Mac (input in the last minute, unlocked), it's been a minute since they
    /// dropped (not while walking out of range), and 30 s since the last try.
    public static func shouldReconnect(_ r: Reconnect) -> Bool {
        !r.locked && !r.heldOff && r.idle < 60
            && (r.sinceDisconnect ?? .infinity) >= 60
            && (r.sinceAttempt ?? .infinity) >= 30
    }

    /// A disconnect with input in the last 5 s was the user's doing (the Bluetooth menu).
    public static func deliberate(idleAtDisconnect: Double) -> Bool { idleAtDisconnect < 5 }
}
