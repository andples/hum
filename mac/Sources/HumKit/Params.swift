import Foundation

/// A verb's argument, as `complete` describes it (PROTOCOL.md, Params): a range edited with a
/// slider, or a choice from a list.
public struct Param: Decodable, Equatable, Sendable {
    public struct Option: Decodable, Equatable, Sendable {
        public let label: String
        public let command: String
        public init(label: String, command: String) { self.label = label; self.command = command }
    }

    /// range | choice
    public let type: String
    public let title: String
    // range
    public let min: Double?
    public let max: Double?
    public let step: Double?
    public let value: Double?
    /// "time" shows and reads m:ss.
    public let format: String?
    /// With `{}` where the value goes, e.g. `vol {}`.
    public let command: String?
    /// Apply while adjusting (volume), not only on Return (seek).
    public let live: Bool?
    // choice
    public let options: [Option]?
    public let current: Int?

    public init(type: String, title: String, min: Double? = nil, max: Double? = nil, step: Double? = nil,
                value: Double? = nil, format: String? = nil, command: String? = nil, live: Bool? = nil,
                options: [Option]? = nil, current: Int? = nil) {
        self.type = type; self.title = title; self.min = min; self.max = max; self.step = step
        self.value = value; self.format = format; self.command = command; self.live = live
        self.options = options; self.current = current
    }

    public var isRange: Bool { type == "range" }
    public var lower: Double { min ?? 0 }
    public var upper: Double { max ?? 100 }

    public func clamp(_ v: Double) -> Double { Swift.min(upper, Swift.max(lower, v.rounded())) }

    /// "40", or "1:05" for time.
    public func format(_ v: Double) -> String {
        let n = Int(v.rounded())
        return format == "time" ? String(format: "%d:%02d", n / 60, n % 60) : "\(n)"
    }

    /// Reads typed text: "40", or "1:05" / "65" for time. Nil if it isn't a number.
    public func parse(_ s: String) -> Double? {
        let t = s.trimmingCharacters(in: .whitespaces)
        if format == "time", let i = t.firstIndex(of: ":") {
            guard let m = Int(t[..<i]), let sec = Int(t[t.index(after: i)...]), (0..<60).contains(sec) else { return nil }
            return Double(m * 60 + sec)
        }
        return Int(t).map(Double.init)
    }

    /// The command for a range value: `vol 40`.
    public func command(for v: Double) -> String? {
        command?.replacingOccurrences(of: "{}", with: "\(Int(clamp(v)))")
    }
}

/// Key-repeat acceleration: quick repeats grow the step 1×, 2×, 5×, 10×.
/// `doCommandBy` has no key-up, so a gap between presses is what ends a run.
public struct Accelerator: Sendable {
    public static let gap: TimeInterval = 0.6
    private var last: TimeInterval?
    private var streak = 0

    public init() {}

    public mutating func multiplier(at now: TimeInterval) -> Double {
        if let l = last, now - l < Self.gap { streak += 1 } else { streak = 0 }
        last = now
        switch streak {
        case ..<3: return 1
        case ..<7: return 2
        case ..<13: return 5
        default: return 10
        }
    }
}
