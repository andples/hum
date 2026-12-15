import AppKit
import CoreAudio
import Foundation
import HumKit

/// Follows the Mac's audio output and the user walking away (docs/PROTOCOL.md, "Walking away").
///
/// - spotifyd picks the output device when it starts and keeps it, so a new default output
///   restarts its launchd job and, if hum's player was playing, moves playback back to it.
/// - Headphones leaving is different (`spotify.headphones_left = "pause"`): hum's player is
///   paused on the CoreAudio event itself, then the daemon hands playback to the phone or keeps
///   it paused. The restart still happens, but nothing resumes on the speakers.
/// - Locking the screen or sleeping (when in `spotify.away_on`) also hands off.
@MainActor
final class AudioOutputFollower {
    static let playerLabel = "com.andples.hum.spotifyd"
    private let client: HumClient
    /// Shows a toast (set by the app delegate).
    var toast: ((String) -> Void)?
    /// Called with the settings after each load (the headphones watcher uses them).
    var onSettings: ((Away.Settings) -> Void)?
    private var pending: DispatchWorkItem?
    /// One restart at a time: a newer output change cancels the one in progress.
    private var restart: Task<Void, Never>?
    /// The output the player was last restarted for.
    private var lastDevice = AudioOutputFollower.defaultOutput()
    /// The current default output and its transport, read while it's still there: once
    /// AirPods are gone, their properties can't be read.
    private var watched = AudioOutputFollower.defaultOutput()
    private var watchedTransport = AudioOutputFollower.transport(of: AudioOutputFollower.defaultOutput())
    /// Headphones left recently: the restart that follows must not resume on the speakers.
    private var headphonesLeftAt: Date?
    private var settings = Away.Settings()
    /// A restart was cancelled by a newer output change before it brought playback back: the
    /// next one still has to (nil: nothing owed; else whether it was playing).
    private var owed: Bool?

    init(client: HumClient) { self.client = client }

    func start() {
        var addr = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDefaultOutputDevice,
                                              mScope: kAudioObjectPropertyScopeGlobal,
                                              mElement: kAudioObjectPropertyElementMain)
        AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &addr, .main) { [weak self] _, _ in
            MainActor.assumeIsolated { self?.changed() }
        }
        let dnc = DistributedNotificationCenter.default()
        dnc.addObserver(forName: .init("com.apple.screenIsLocked"), object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.walkedAway("lock") }
        }
        dnc.addObserver(forName: .init("com.apple.screenIsUnlocked"), object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.unlocked() }
        }
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.willSleepNotification, object: nil,
                                                          queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.goingToSleep() }
        }
        loadSettings()
    }

    /// Re-reads the walking-away settings (at start and after a config change).
    func loadSettings() {
        client.send("config", nil, onEvent: nil) { [weak self] result in
            guard case .success(let v) = result, let cfg = v as? [String: Any] else { return }
            let s = Away.Settings(config: cfg)
            DispatchQueue.main.async { self?.settings = s; self?.onSettings?(s) }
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

    static func transport(of device: AudioDeviceID) -> UInt32 {
        var t = UInt32(0)
        var size = UInt32(MemoryLayout<UInt32>.size)
        var addr = AudioObjectPropertyAddress(mSelector: kAudioDevicePropertyTransportType,
                                              mScope: kAudioObjectPropertyScopeGlobal,
                                              mElement: kAudioObjectPropertyElementMain)
        AudioObjectGetPropertyData(device, &addr, 0, nil, &size, &t)
        return t
    }

    private func changed() {
        let now = Self.defaultOutput()
        if now != watched {
            let left = Away.onOutputChange(oldTransport: watchedTransport, setting: settings.headphonesLeft)
            debugLog("audio output: \(watched) → \(now), old transport \(String(format: "%08x", watchedTransport)), \(left)")
            watched = now
            watchedTransport = Self.transport(of: now)
            if left == .headphonesLeft {
                headphonesLeftAt = Date()
                owed = nil
                Task { await headphonesLeft() }
            }
        }
        // Bluetooth devices often switch twice while connecting; restart once it settles.
        pending?.cancel()
        let w = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.restart?.cancel()
            self.restart = Task { @MainActor [weak self] in await self?.restartPlayer() }
        }
        pending = w
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5, execute: w)
    }

    /// Pause first (`headphones_left`), then hand over (`handoff`). Nothing here resumes on hum.
    private func headphonesLeft() async {
        let t0 = Date()
        let r = (try? await client.call("headphones_left")) as? [String: Any]
        let wasPlaying = r?["was_playing"] as? Bool ?? false
        debugLog("audio output: headphones left; paused in \(Int(Date().timeIntervalSince(t0) * 1000)) ms (was playing \(wasPlaying))")
        guard r?["hum_active"] as? Bool == true else { return }
        guard settings.handsOff(on: "headphones") else {
            if wasPlaying { toast?("Paused: headphones disconnected") }
            return
        }
        await handoff("headphones", wasPlaying: wasPlaying)
    }

    private func handoff(_ reason: String, wasPlaying: Bool = false) async {
        let r = (try? await client.call("handoff", ["reason": reason, "was_playing": wasPlaying])) as? [String: Any]
        let message = r?["message"] as? String ?? ""
        debugLog("away (\(reason)): \(r?["action"] as? String ?? "failed") \(message)")
        if !message.isEmpty { toast?(message) }
    }

    private func walkedAway(_ trigger: String) {
        guard settings.handsOff(on: trigger) else { return }
        Task { await handoff(trigger) }
    }

    /// Sleep gives only a few seconds: wait for the handoff here, at most 3 s.
    private func goingToSleep() {
        guard settings.handsOff(on: "sleep") else { return }
        let done = DispatchSemaphore(value: 0)
        let t0 = Date()
        // `send` replies on the client's own thread, so waiting on main can't deadlock.
        client.send("handoff", ["reason": "sleep", "was_playing": false], onEvent: nil) { _ in done.signal() }
        let ok = done.wait(timeout: .now() + 3) == .success
        debugLog("away (sleep): \(ok ? "done" : "timed out") in \(Int(Date().timeIntervalSince(t0) * 1000)) ms")
    }

    private func unlocked() {
        guard settings.returnOnUnlock else { return }
        Task {
            let r = (try? await client.call("come_back", ["reason": "unlock"])) as? [String: Any]
            if let m = r?["message"] as? String, !m.isEmpty { toast?(m) }
        }
    }

    /// The headphones connected to the Mac again: once the player has restarted on them, bring
    /// back the music walking away moved to the phone (the daemon checks it's the same music).
    func headphonesArrived() {
        Task {
            // The output change settles (1.5 s) before the restart starts.
            try? await Task.sleep(for: .seconds(3))
            await restart?.value
            for _ in 0..<20 {
                let devices = (try? await client.call("devices")) as? [[String: Any]] ?? []
                if devices.contains(where: { settings.isPlayer($0["name"] as? String) }) { break }
                try? await Task.sleep(for: .milliseconds(500))
            }
            // Connected, but the Mac still plays somewhere else: never move the music to the
            // speakers. A phone paused to make room carries on.
            guard Away.isWireless(Self.transport(of: Self.defaultOutput())) else {
                debugLog("headphones back, but they aren't the output: not moving playback")
                _ = try? await client.call("give_back_room")
                return
            }
            let r = (try? await client.call("come_back", ["reason": "headphones"])) as? [String: Any]
            debugLog("headphones back: \(r?["action"] as? String ?? "failed")")
            if let m = r?["message"] as? String, !m.isEmpty { toast?(m) }
        }
    }

    private func restartPlayer() async {
        let now = Self.defaultOutput()
        let moved = now != lastDevice
        guard moved || owed != nil else { return }
        lastDevice = now
        let job = "gui/\(getuid())/\(Self.playerLabel)"
        guard await Self.launchctlAsync(["print", job]) else { return }
        // After headphones left, restart so the player is ready for the next output, but never
        // move playback back to it or resume: that would play on the speakers.
        let quiet = headphonesLeftAt.map { Date().timeIntervalSince($0) < 15 } ?? false
        if quiet {
            debugLog("audio output changed after headphones left; restarting player, not resuming")
            owed = nil
            _ = await Self.launchctlAsync(["kickstart", "-k", job])
            return
        }
        let player = settings.player
        let state = (try? await client.call("status")) as? [String: Any]
        var active = settings.isPlayer((state?["device"] as? [String: Any])?["name"] as? String)
        var playing = active && (state?["is_playing"] as? Bool ?? false)
        if let owed { active = true; playing = playing || owed }
        debugLog("audio output changed; restarting player (active \(active), playing \(playing))")
        owed = active ? playing : nil
        if moved { _ = await Self.launchctlAsync(["kickstart", "-k", job]) }
        guard active else { return }
        var back = false
        for _ in 0..<20 {
            try? await Task.sleep(for: .milliseconds(500))
            if Task.isCancelled { return }
            let devices = (try? await client.call("devices")) as? [[String: Any]] ?? []
            if devices.contains(where: { settings.isPlayer($0["name"] as? String) }) { back = true; break }
        }
        // Never came back: don't send `device hum` (an unknown name would go to the agent).
        guard back, !Task.isCancelled else {
            debugLog("audio output: player didn't come back")
            if !Task.isCancelled { owed = nil }
            return
        }
        owed = nil
        // Not the user's doing: kept out of the history (and refused while the speakers are locked).
        _ = try? await client.call("run", ["input": "device \(player)", "record": false])
        if playing { _ = try? await client.call("run", ["input": "play", "record": false]) }
    }

    /// `launchctl` off the main thread (kickstart -k waits for spotifyd to die).
    static func launchctlAsync(_ args: [String]) async -> Bool {
        await Task.detached { launchctl(args) }.value
    }

    @discardableResult
    nonisolated static func launchctl(_ args: [String]) -> Bool {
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
