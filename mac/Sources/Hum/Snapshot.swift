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
        let empty = BarModel(client: client)
        write(BarView(model: empty), to: dir + "/bar-empty.png")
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
