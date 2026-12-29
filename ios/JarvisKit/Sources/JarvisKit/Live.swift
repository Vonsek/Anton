import Foundation

/// One named step of a turn. The host only sends a kind of step and at most a
/// file or tool name, never a command or a message.
public struct LiveStep: Decodable, Equatable, Hashable, Sendable {
    /// A key in the shared catalog, which can hold `{object}`.
    public var key: String
    public var object: String?
    /// The step in the host's language, for a key this app does not know yet.
    public var text: String
    public var at: Int64

    enum CodingKeys: String, CodingKey { case key, object, text, at }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        key = c.value(.key, "")
        object = c.value(.object, nil as String?)
        text = c.value(.text, "")
        at = c.value(.at, 0)
    }
}

/// What an agent does right now.
public struct LiveActivity: Decodable, Equatable, Sendable {
    public var kind: String
    public var key: String
    public var object: String?
    /// The short phrase and the whole sentence in the host's language.
    public var short: String
    public var text: String
    public var member: String
    /// The agent waits for the owner's decision and does nothing until then.
    public var waiting: Bool
    public var startedAt: Int64?
    public var updatedAt: Int64
    public var steps: Int
    /// The turn is longer than the host has read, so times and counts are at least.
    public var stepsMore: Bool
    public var recent: [LiveStep]

    enum CodingKeys: String, CodingKey {
        case kind, key, object, short, text, member, waiting, startedAt, updatedAt, steps, stepsMore, recent
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        kind = try c.decode(String.self, forKey: .kind)
        key = c.value(.key, "")
        object = c.value(.object, nil as String?)
        short = c.value(.short, "")
        text = c.value(.text, "")
        member = c.value(.member, "")
        waiting = c.value(.waiting, false)
        startedAt = c.value(.startedAt, nil as Int64?)
        updatedAt = c.value(.updatedAt, 0)
        steps = c.value(.steps, 0)
        stepsMore = c.value(.stepsMore, false)
        recent = c.value(.recent, [])
    }

    /// How long the turn has run on the host's clock, such as "2 min".
    public func elapsed(at now: Int64) -> String? {
        guard let startedAt, now > 0 else { return nil }
        return Self.span(now - startedAt) + (stepsMore ? "+" : "")
    }

    /// How long nothing new has happened, once that is worth saying.
    public func quiet(at now: Int64) -> String? {
        guard updatedAt > 0, now - updatedAt >= 60_000 else { return nil }
        return Self.span(now - updatedAt)
    }

    /// "12 s", "4 min", "1 h 5 min".
    public static func span(_ milliseconds: Int64) -> String {
        let seconds = max(0, milliseconds) / 1000
        if seconds < 60 { return "\(seconds) s" }
        if seconds < 3600 { return "\(seconds / 60) min" }
        return "\(seconds / 3600) h \(seconds % 3600 / 60) min"
    }
}
