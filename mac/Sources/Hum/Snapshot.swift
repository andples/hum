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
        model.text = "play"
        model.items = [
            Completion(label: "play", detail: "resume, or play a search result", kind: "verb", replace: "play ", run: false),
            Completion(label: "playlist", detail: "play one of your playlists", kind: "verb", replace: "playlist ", run: false),
            Completion(label: "play album", detail: "(album) [repeat] [shuffle]", kind: "skill", replace: "play album ", run: false),
            Completion(label: "play artist", detail: "(artist) [deep cuts] [shuffle]", kind: "skill", replace: "play artist ", run: false),
        ]
        model.selected = 0
        model.state = try? Decode.value(["is_playing": true, "progress_s": 83,
                                         "device": ["name": "hum", "volume": 60],
                                         "item": ["name": "DNA.", "artists": "Kendrick Lamar", "duration_s": 185]],
                                        as: PlayerState.self)
        write(BarView(model: model), to: dir + "/bar-skills.png")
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
            HistoryEntry(at: now - 40, input: "play album damn shuffle", kind: "agent",
                         message: "Playing DAMN. by Kendrick Lamar with shuffle on and repeat off. I picked the standard edition, not the Collectors Edition.",
                         tools: ["search \u{201C}DAMN. Kendrick Lamar\u{201D}", "play", "repeat off"],
                         usage: RunUsage(tokens: 14_210, cost: 0.031)),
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
        res.run?.usage = RunUsage(tokens: 61_400, cost: 0.14)
        write(BarView(model: res), to: dir + "/bar-result.png")
        let long = BarModel(client: client)
        long.maxBody = 300
        long.run = .init(input: "my taste", steps: (1...7).map { "step \($0)" },
                         message: Array(repeating: "core: a long line of analysis that keeps going to fill the width of the bar.", count: 14).joined(separator: "\n"),
                         working: false)
        long.state = model.state
        write(BarView(model: long), to: dir + "/bar-long.png")
        let vol = BarModel(client: client)
        vol.state = model.state
        vol.openEditor(Param(type: "range", title: "Volume", min: 0, max: 100, step: 1, value: 40, command: "vol {}", live: true))
        write(BarView(model: vol), to: dir + "/edit-volume.png")
        let seek = BarModel(client: client)
        seek.state = model.state
        seek.openEditor(Param(type: "range", title: "Seek", min: 0, max: 185, step: 1, value: 83, format: "time", command: "seek {}"))
        write(BarView(model: seek), to: dir + "/edit-seek.png")
        let rep = BarModel(client: client)
        rep.state = model.state
        rep.openEditor(Param(type: "choice", title: "Repeat", options: [.init(label: "Off", command: "repeat off"),
            .init(label: "Album or playlist", command: "repeat context"), .init(label: "Track", command: "repeat track")], current: 0))
        rep.editor?.choice = 1
        write(BarView(model: rep), to: dir + "/edit-repeat.png")
        let err = BarModel(client: client)
        err.state = model.state
        err.run = .init(input: "vol", message: "Agent request failed (400)", failed: true, working: false,
                        detail: "Anthropic API 400: tools.20.advisor_20260301.max_tokens: Input should be greater than or equal to 1024",
                        showDetail: true)
        write(BarView(model: err), to: dir + "/error.png")
        let use = BarModel(client: client)
        use.run = .init(input: "usage", message: "         cost      in    out  calls\n24h     $0.31   92.4k   1.2k     11\n7d      $1.84  611.0k   8.4k     64\n30d     $3.02    1.02M  14.1k    113\nall     $3.02    1.02M  14.1k    113",
                        working: false, mono: true)
        use.state = model.state
        write(BarView(model: use), to: dir + "/bar-usage.png")
        exit(0)
    }

    private static func write(_ view: BarView, to path: String) {
        BarMiddle.updateScroll(view.model, colors: Settings.shared.colors)
        write(AnyView(view), to: path)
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
