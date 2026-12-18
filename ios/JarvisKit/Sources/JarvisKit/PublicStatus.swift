import Foundation

/// Only this projection can leave the app for the widget or lock screen.
public struct PublicStatus: Codable, Hashable, Sendable {
    public let working: Int
    public let needs: Int
    public let at: Date

    public init(_ snapshot: JarvisState, at: Date) {
        working = snapshot.teams.reduce(0) { count, team in
            count + min(10000, max(0, team.working))
        }
        needs = snapshot.needs.count
        self.at = at
    }
}
