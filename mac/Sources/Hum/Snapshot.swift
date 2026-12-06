import AppKit
import HumKit
import SwiftUI

/// `HUM_SNAPSHOT=<dir> Hum.app/Contents/MacOS/Hum` renders the bar and a toast with sample
/// data to PNGs and quits. For checking the look without opening the panels.
@MainActor
enum Snapshot {
    static func runIfAsked(client: HumClient) -> Bool {
        guard let dir = ProcessInfo.processInfo.environment["HUM_SNAPSHOT"] else { return false }
        let follower = ThemeFollower(app: "hum-snapshot", version: "0")
        follower.onChange = { Settings.shared.palette = $0 }
        follower.start()
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))
        follower.stop()
        let model = BarModel(client: client)
        model.text = "play humb"
        model.items = [
            Completion(label: "HUMBLE.", detail: "Kendrick Lamar", kind: "track", replace: "play spotify:track:x", run: true),
            Completion(label: "Humble Pie", detail: "artist", kind: "artist", replace: "play spotify:artist:x", run: true),
            Completion(label: "Humbug", detail: "Arctic Monkeys", kind: "album", replace: "play spotify:album:x", run: true),
            Completion(label: "play", detail: nil, kind: "verb", replace: "play ", run: false),
        ]
        model.selected = 0
        model.state = try? Decode.value(["is_playing": true, "progress_s": 83,
                                         "device": ["name": "hum", "volume": 60],
                                         "item": ["name": "DNA.", "artists": "Kendrick Lamar", "duration_s": 185]],
                                        as: PlayerState.self)
        write(BarView(model: model), to: dir + "/bar.png")
        let hist = BarModel(client: client)
        let now = Int(Date().timeIntervalSince1970)
        hist.history = [
            HistoryEntry(at: now - 40, input: "/play_album damn shuffle", kind: "agent",
                         message: "Playing DAMN. by Kendrick Lamar with shuffle on and repeat off. I picked the standard edition, not the Collectors Edition.",
                         tools: ["search \u{201C}DAMN. Kendrick Lamar\u{201D}", "play", "repeat off"]),
            HistoryEntry(at: now - 300, input: "vol +", kind: "command", message: "Volume 35", tools: []),
            HistoryEntry(at: now - 4000, input: "playlist jazz", kind: "error", message: "no match for 'jazz'", tools: []),
        ]
        hist.historySel = 0
        hist.state = model.state
        write(BarView(model: hist), to: dir + "/bar-history.png")
        let res = BarModel(client: client)
        res.run = .init(input: "make a private playlist of every kendrick lamar studio album",
                        steps: ["search \u{201C}Kendrick Lamar\u{201D}", "artist albums", "create \u{201C}Kendrick Lamar \u{2014} Studio Albums\u{201D}"],
                        message: "I created the private playlist \u{201C}Kendrick Lamar \u{2014} Studio Albums\u{201D} with 90 tracks: Section.80, good kid, m.A.A.d city, To Pimp A Butterfly, DAMN., Mr. Morale & The Big Steppers and GNX, in release order.\n\nI left out Overly Dedicated (a mixtape), untitled unmastered. and the Black Panther soundtrack.",
                        failed: false, working: false)
        res.state = model.state
        write(BarView(model: res), to: dir + "/bar-result.png")
        exit(0)
    }

    private static func write<V: View>(_ view: V, to path: String) {
        let host = NSHostingView(rootView: view.padding(30).background(Color.gray.opacity(0.5)))
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        let window = NSWindow(contentRect: host.frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = host
        host.layoutSubtreeIfNeeded()
        host.display()
        guard let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { return }
        host.cacheDisplay(in: host.bounds, to: rep)
        try? rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: path))
    }
}
