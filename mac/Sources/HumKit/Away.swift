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

        public init() {}

        public init(config: [String: Any]) {
            let sp = config["spotify"] as? [String: Any] ?? [:]
            if let d = sp["device"] as? String, !d.isEmpty { player = d }
            if let h = sp["headphones_left"] as? String { headphonesLeft = h }
            if let a = sp["away_on"] as? [String] { awayOn = Set(a) }
            returnOnUnlock = sp["return_on_unlock"] as? Bool ?? false
        }

        /// A lock or sleep (`trigger`) counts as walking away.
        public func handsOff(on trigger: String) -> Bool { awayOn.contains(trigger) }
    }
}
