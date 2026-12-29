/// Which waiting items the owner has already been told about. It holds the
/// host's opaque IDs and times, never message text.
public struct AttentionLedger: Codable, Equatable, Sendable {
    private var known: Set<String> = []

    public init() {}

    /// The same worker can fail again, and a chat can get another reply. The
    /// host's time separates the new occurrence from the one already seen.
    private static func keys(_ snapshot: JarvisState) -> Set<String> {
        Set(snapshot.needs.map { "\($0.id)@\($0.at)" })
    }

    /// Everything the host lists while the app is on screen counts as seen.
    public mutating func see(_ snapshot: JarvisState) {
        known = Self.keys(snapshot)
    }

    /// What is new since the last look. Asking again returns nothing.
    public mutating func take(_ snapshot: JarvisState) -> [Need] {
        let fresh = snapshot.needs.filter { $0.kind != .unknown && !known.contains("\($0.id)@\($0.at)") }
        see(snapshot)
        return fresh
    }
}
