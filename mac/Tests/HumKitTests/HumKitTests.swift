import CoreAudio
import XCTest
@testable import HumKit

final class KeySpecTests: XCTestCase {
    func testParsesNormalizedSpec() {
        let k = KeySpec("ctrl+alt+space")
        XCTAssertEqual(k?.mods, [.ctrl, .alt])
        XCTAssertEqual(k?.key, "space")
        XCTAssertEqual(k?.display, "⌃⌥Space")
    }

    func testAliasesAndDisplayOrder() {
        let k = KeySpec("cmd+shift+opt+control+right")
        XCTAssertEqual(k?.mods, [.cmd, .shift, .alt, .ctrl])
        XCTAssertEqual(k?.display, "⌃⌥⇧⌘→")
    }

    func testRejectsBadSpecs() {
        XCTAssertNil(KeySpec(""))
        XCTAssertNil(KeySpec("ctrl+"))
        XCTAssertNil(KeySpec("hyper+a"))
    }

    func testFixedAndLayoutKeys() {
        XCTAssertNotNil(KeySpec.fixedKeyCodes["f12"])
        XCTAssertNotNil(KeySpec.fixedKeyCodes["left"])
        XCTAssertEqual(KeySpec("ctrl+alt+l")?.character, "l")
        XCTAssertEqual(KeySpec("ctrl+alt+comma")?.character, ",")
        XCTAssertNil(KeySpec("ctrl+alt+bogus")?.character)
    }
}

final class ThemeTests: XCTestCase {
    func testMixMatchesSpec() {
        XCTAssertEqual(mix("#ff0000", "#000000", 0.35), "#a60000")
        XCTAssertEqual(mix("#000000", "#ffffff", 0), "#000000")
        XCTAssertNil(mix("red", "#000000", 0.5))
    }

    func testFollowerReadsPaletteAndWritesHeartbeat() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("hum-uth-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let data = root.appendingPathComponent(".local/share/utheme")
        let gen = data.appendingPathComponent("generations/g1")
        try FileManager.default.createDirectory(at: gen, withIntermediateDirectories: true)
        let palette = Dictionary(uniqueKeysWithValues: ThemeFollower.needs.map { ($0, "#112233") })
        try JSONSerialization.data(withJSONObject: palette).write(to: gen.appendingPathComponent("palette.json"))
        try JSONSerialization.data(withJSONObject: ["protocol": 1, "id": "nord", "name": "Nord", "mode": "dark",
                                                    "generation": "g1"])
            .write(to: gen.appendingPathComponent("theme.json"))
        try FileManager.default.createSymbolicLink(at: data.appendingPathComponent("current"), withDestinationURL: gen)

        setenv("UTHEME_HOME", root.path, 1)
        defer { unsetenv("UTHEME_HOME") }
        let f = ThemeFollower(app: "hum-test", version: "0")
        let got = expectation(description: "palette")
        var palette_: Palette?
        f.onChange = { palette_ = $0; got.fulfill() }
        f.start()
        wait(for: [got], timeout: 2)
        XCTAssertEqual(palette_?.name, "Nord")
        XCTAssertEqual(palette_?.hex("accent"), "#112233")
        let beat = root.appendingPathComponent(".local/state/utheme/clients/hum-test-\(getpid()).json")
        let obj = try JSONSerialization.jsonObject(with: Data(contentsOf: beat)) as? [String: Any]
        XCTAssertEqual(obj?["generation"] as? String, "g1")
        f.stop()
        XCTAssertFalse(FileManager.default.fileExists(atPath: beat.path))
    }
}

final class ClientTests: XCTestCase {
    func testSocketPathRules() {
        XCTAssertEqual(HumClient.defaultSocketPath(env: ["HUM_SOCKET": "/x.sock"], home: "/h"), "/x.sock")
        XCTAssertEqual(HumClient.defaultSocketPath(env: ["XDG_RUNTIME_DIR": "/run"], home: "/h"), "/run/hum.sock")
        XCTAssertEqual(HumClient.defaultSocketPath(env: [:], home: "/h"), "/h/.local/state/hum/hum.sock")
    }

    func testDecodesCompletionsAndState() throws {
        let c = try Decode.value(["label": "HUMBLE.", "detail": "Kendrick Lamar", "kind": "track",
                                  "replace": "play spotify:track:x", "run": true], as: Completion.self)
        XCTAssertTrue(c.run)
        let s = try Decode.value(["is_playing": true, "progress_s": 83, "repeat": "off",
                                  "item": ["name": "DNA.", "duration_s": 185]], as: PlayerState.self)
        XCTAssertEqual(s.item?.name, "DNA.")
        XCTAssertEqual(clock(83), "1:23")
    }

    /// Against a real daemon when HUM_TEST_SOCKET points at one.
    func testLiveDaemon() async throws {
        guard let path = ProcessInfo.processInfo.environment["HUM_TEST_SOCKET"] else { throw XCTSkip("no daemon") }
        let c = HumClient(socketPath: path)
        let ping = try await c.call("ping") as? [String: Any]
        XCTAssertNotNil(ping?["version"])
        async let a = c.call("complete", ["input": "nex"])
        async let b = c.call("keys", ["platform": "mac"])
        let (ra, rb) = try await (a, b)
        XCTAssertNotNil((ra as? [String: Any])?["items"])
        XCTAssertNotNil((rb as? [String: Any])?["bindings"])
    }

    func testParamParseFormatClamp() {
        let seek = Param(type: "range", title: "Seek", min: 0, max: 200, step: 1, value: 10, format: "time", command: "seek {}")
        XCTAssertEqual(seek.parse("1:05"), 65)
        XCTAssertEqual(seek.parse("65"), 65)
        XCTAssertNil(seek.parse("1:75"))
        XCTAssertEqual(seek.format(65), "1:05")
        XCTAssertEqual(seek.command(for: 500), "seek 200")
        let vol = Param(type: "range", title: "Volume", min: 0, max: 100, command: "vol {}", live: true)
        XCTAssertEqual(vol.parse("4o"), nil)
        XCTAssertEqual(vol.command(for: -3), "vol 0")
        XCTAssertEqual(vol.format(40.4), "40")
    }

    func testAcceleratorGrowsOnRepeatsAndResets() {
        var a = Accelerator()
        let steps = (0..<16).map { a.multiplier(at: Double($0) * 0.05) }
        XCTAssertEqual(Array(steps.prefix(3)), [1, 1, 1])
        XCTAssertEqual(steps[3], 2)
        XCTAssertEqual(steps[7], 5)
        XCTAssertEqual(steps[15], 10)
        XCTAssertEqual(a.multiplier(at: 10), 1)
    }

    func testOutcomeIgnoresOtherDataShapes() throws {
        let devices: [String: Any] = ["kind": "command", "message": "hum, iPhone", "data": [["name": "hum"]]]
        let o = try Decode.value(devices, as: Outcome.self)
        XCTAssertEqual(o.message, "hum, iPhone")
        XCTAssertNil(o.usage)
        let agent: [String: Any] = ["kind": "agent", "message": "ok", "data": ["usage": ["tokens": 10, "cost": 0.01]]]
        XCTAssertEqual(try Decode.value(agent, as: Outcome.self).usage?.tokens, 10)
    }

    func testCompletionDecodesParam() throws {
        let raw: [String: Any] = ["label": "vol", "detail": "", "kind": "verb", "replace": "vol ", "run": false,
                                  "param": ["type": "range", "title": "Volume", "min": 0, "max": 100, "value": 40,
                                            "command": "vol {}", "live": true]]
        let c = try Decode.value(raw, as: Completion.self)
        XCTAssertEqual(c.param?.value, 40)
        XCTAssertEqual(c.param?.live, true)
    }
}

final class AwayTests: XCTestCase {
    func testHeadphonesLeavingNeverFollowsToTheSpeakers() {
        for t in [kAudioDeviceTransportTypeBluetooth, kAudioDeviceTransportTypeBluetoothLE, kAudioDeviceTransportTypeAirPlay] {
            XCTAssertEqual(Away.onOutputChange(oldTransport: t, setting: "pause"), .headphonesLeft)
            XCTAssertEqual(Away.onOutputChange(oldTransport: t, setting: "follow"), .follow)
            // An unknown value is treated as the safe default.
            XCTAssertEqual(Away.onOutputChange(oldTransport: t, setting: ""), .headphonesLeft)
        }
        for t in [kAudioDeviceTransportTypeBuiltIn, kAudioDeviceTransportTypeUSB, kAudioDeviceTransportTypeHDMI, UInt32(0)] {
            XCTAssertEqual(Away.onOutputChange(oldTransport: t, setting: "pause"), .follow)
        }
    }

    func testSettingsFromConfig() {
        XCTAssertEqual(Away.Settings(config: [:]), Away.Settings())
        let s = Away.Settings(config: ["spotify": ["device": "den", "headphones_left": "follow",
                                                   "away_on": ["lock"], "return_on_unlock": true]])
        XCTAssertEqual(s.player, "den")
        XCTAssertEqual(s.headphonesLeft, "follow")
        XCTAssertTrue(s.isPlayer("Den (spotifyd)"), "part of the name, any case, as the daemon matches it")
        XCTAssertFalse(s.isPlayer("iPhone"))
        XCTAssertFalse(s.isPlayer(nil))
        XCTAssertTrue(s.handsOff(on: "lock"))
        XCTAssertFalse(s.handsOff(on: "sleep"))
        XCTAssertTrue(s.returnOnUnlock)
        XCTAssertTrue(Away.Settings().handsOff(on: "sleep"))
        XCTAssertFalse(Away.Settings().handsOff(on: "lock"))
        let h = Away.Settings(config: ["spotify": ["headphones": "WH-1000XM6", "reconnect_headphones": false]])
        XCTAssertEqual(h.headphones, "WH-1000XM6")
        XCTAssertFalse(h.reconnectHeadphones)
        XCTAssertTrue(Away.Settings().reconnectHeadphones)
    }

    func testReconnect() {
        let back = Away.Reconnect(idle: 3, locked: false, sinceDisconnect: 600, sinceAttempt: nil, heldOff: false)
        XCTAssertTrue(Away.shouldReconnect(back))
        var r = back; r.idle = 300
        XCTAssertFalse(Away.shouldReconnect(r), "nobody at the Mac")
        r = back; r.locked = true
        XCTAssertFalse(Away.shouldReconnect(r))
        r = back; r.sinceDisconnect = 20
        XCTAssertFalse(Away.shouldReconnect(r), "just walked out of range")
        r = back; r.sinceDisconnect = nil
        XCTAssertTrue(Away.shouldReconnect(r), "with the phone since before the app started")
        r = back; r.sinceAttempt = 10
        XCTAssertFalse(Away.shouldReconnect(r))
        r = back; r.heldOff = true
        XCTAssertFalse(Away.shouldReconnect(r), "disconnected on purpose")
        XCTAssertTrue(Away.deliberate(idleAtDisconnect: 1))
        XCTAssertFalse(Away.deliberate(idleAtDisconnect: 40))
    }
}
