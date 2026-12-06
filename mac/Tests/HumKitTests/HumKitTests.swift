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
}
