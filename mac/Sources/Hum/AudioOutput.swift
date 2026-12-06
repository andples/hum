import CoreAudio
import Foundation
import HumKit

/// spotifyd picks the Mac's output device when it starts and keeps it, so headphones connected
/// later stay silent. On a change of the default output this restarts spotifyd's launchd job
/// and, if hum's player was the one playing, moves playback back to it.
@MainActor
final class AudioOutputFollower {
    static let playerLabel = "com.andples.hum.spotifyd"
    private let client: HumClient
    private var pending: DispatchWorkItem?
    private var lastDevice = AudioOutputFollower.defaultOutput()

    init(client: HumClient) { self.client = client }

    func start() {
        var addr = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDefaultOutputDevice,
                                              mScope: kAudioObjectPropertyScopeGlobal,
                                              mElement: kAudioObjectPropertyElementMain)
        AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &addr, .main) { [weak self] _, _ in
            MainActor.assumeIsolated { self?.changed() }
        }
    }

    static func defaultOutput() -> AudioDeviceID {
        var id = AudioDeviceID(0)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        var addr = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDefaultOutputDevice,
                                              mScope: kAudioObjectPropertyScopeGlobal,
                                              mElement: kAudioObjectPropertyElementMain)
        AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &addr, 0, nil, &size, &id)
        return id
    }

    private func changed() {
        // Bluetooth devices often switch twice while connecting; act once it settles.
        pending?.cancel()
        let w = DispatchWorkItem { [weak self] in
            Task { @MainActor in await self?.restartPlayer() }
        }
        pending = w
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5, execute: w)
    }

    private func restartPlayer() async {
        let now = Self.defaultOutput()
        guard now != lastDevice else { return }
        lastDevice = now
        guard Self.launchctl(["print", "gui/\(getuid())/\(Self.playerLabel)"]) else { return }
        let player = ((try? await client.call("config")) as? [String: Any])
            .flatMap { ($0["spotify"] as? [String: Any])?["device"] as? String } ?? "hum"
        let state = (try? await client.call("status")) as? [String: Any]
        let active = ((state?["device"] as? [String: Any])?["name"] as? String) == player
        let playing = active && (state?["is_playing"] as? Bool ?? false)
        debugLog("audio output changed; restarting player (active \(active), playing \(playing))")
        _ = Self.launchctl(["kickstart", "-k", "gui/\(getuid())/\(Self.playerLabel)"])
        guard active else { return }
        for _ in 0..<20 {
            try? await Task.sleep(for: .milliseconds(500))
            let devices = (try? await client.call("devices")) as? [[String: Any]] ?? []
            if devices.contains(where: { $0["name"] as? String == player }) { break }
        }
        _ = try? await client.call("run", ["input": "device \(player)"])
        if playing { _ = try? await client.call("run", ["input": "play"]) }
    }

    @discardableResult
    static func launchctl(_ args: [String]) -> Bool {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/bin/launchctl")
        p.arguments = args
        p.standardOutput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        guard (try? p.run()) != nil else { return false }
        p.waitUntilExit()
        return p.terminationStatus == 0
    }
}
