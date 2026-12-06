import Foundation

/// One autocomplete item (`complete`).
public struct Completion: Decodable, Equatable, Sendable {
    public let label: String
    public let detail: String?
    public let kind: String
    public let replace: String
    public let run: Bool
    /// The verb's argument, when the bar can edit it in place (slider, list).
    public let param: Param?

    public init(label: String, detail: String?, kind: String, replace: String, run: Bool, param: Param? = nil) {
        self.label = label; self.detail = detail; self.kind = kind; self.replace = replace; self.run = run
        self.param = param
    }
}

/// Tokens and cost of one agent run.
public struct RunUsage: Decodable, Equatable, Sendable {
    public let tokens: Int
    public let cost: Double

    public init(tokens: Int, cost: Double) { self.tokens = tokens; self.cost = cost }

    /// "8.3k · $0.02"
    public var label: String {
        let t = tokens >= 1_000_000 ? String(format: "%.2fM", Double(tokens) / 1e6)
            : tokens >= 1000 ? String(format: "%.1fk", Double(tokens) / 1e3) : "\(tokens)"
        let c = cost > 0 && cost < 0.01 ? "<$0.01" : String(format: "$%.2f", cost)
        return "\(t) · \(c)"
    }
}

/// The result of `run` / `ask`. `kind` is command, agent or report (a multi-line table).
public struct Outcome: Decodable, Sendable {
    public struct Data: Decodable, Sendable { public let usage: RunUsage? }
    public let kind: String
    public let message: String
    /// Only an agent run's `{"usage": …}` is read; other shapes (`devices` sends a list) are ignored.
    public let data: Data?

    public var usage: RunUsage? { data?.usage }

    private enum Keys: String, CodingKey { case kind, message, data }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        kind = try c.decode(String.self, forKey: .kind)
        message = try c.decode(String.self, forKey: .message)
        data = try? c.decodeIfPresent(Data.self, forKey: .data)
    }
}

/// `status`.
public struct PlayerState: Decodable, Equatable, Sendable {
    public struct Device: Decodable, Equatable, Sendable {
        public let name: String
        public let volume: Int?
    }
    public struct Item: Decodable, Equatable, Sendable {
        public let uri: String?
        public let name: String
        public let artists: String?
        public let album: String?
        public let duration_s: Int?
    }
    public let is_playing: Bool
    public let progress_s: Int?
    public let shuffle: Bool?
    public let `repeat`: String?
    public let device: Device?
    public let item: Item?
}

public enum Decode {
    /// Decodes a JSON value as returned by `HumClient.call`.
    public static func value<T: Decodable>(_ any: Any, as: T.Type = T.self) throws -> T {
        let data = try JSONSerialization.data(withJSONObject: any, options: [.fragmentsAllowed])
        return try JSONDecoder().decode(T.self, from: data)
    }
}

/// "1:23" from seconds.
public func clock(_ seconds: Int) -> String {
    let s = max(0, seconds)
    return s >= 3600 ? String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60)
                     : String(format: "%d:%02d", s / 60, s % 60)
}

/// One `history` entry: what was run and what came back.
public struct HistoryEntry: Decodable, Equatable, Sendable {
    public let at: Int
    public let input: String
    /// command | agent | report | error
    public let kind: String
    public let message: String
    public let tools: [String]?
    public let usage: RunUsage?
    /// An error's full text, when `message` is its short label.
    public let detail: String?

    public init(at: Int, input: String, kind: String, message: String, tools: [String]?, usage: RunUsage? = nil) {
        self.at = at; self.input = input; self.kind = kind; self.message = message; self.tools = tools
        self.usage = usage
        self.detail = nil
    }
}

/// "now", "5m", "3h", "2d" since a unix time.
public func ago(_ at: Int, now: Date = Date()) -> String {
    let s = max(0, Int(now.timeIntervalSince1970) - at)
    switch s {
    case ..<60: return "now"
    case ..<3600: return "\(s / 60)m"
    case ..<86400: return "\(s / 3600)h"
    default: return "\(s / 86400)d"
    }
}
