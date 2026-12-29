import Foundation

/// A named goal can span several projects. Only its linked tasks contribute
/// to the denominator, independently of the board and recent activity feed.
public struct RoadmapProgress: Equatable, Sendable {
    public struct Item: Identifiable, Equatable, Sendable {
        public enum ID: Hashable, Sendable {
            case link(String)
            case position(Int) // Older hosts did not send stable task IDs.
        }
        public let id: ID
        public let step: NamedRoadmap.Step
        public var missing: Bool { step.status == "missing" }
        public var testedRevision: String? {
            guard !missing, let revision = step.testedRevision?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !revision.isEmpty else { return nil }
            return revision
        }
        public var running: Bool { testedRevision != nil && step.running == true }
    }

    public struct Stage: Identifiable, Equatable, Sendable {
        public let id: Int
        public let milestone: NamedRoadmap.Stage
        public let items: [Item]
        public var total: Int { items.count }
    }

    public let done, total, tested, running, missing: Int
    public let stages: [Stage]

    /// Inconsistent counts or repeated links cannot support a progress claim.
    public init?(_ goal: NamedRoadmap) {
        var seen = Set<String>()
        var stages = [Stage]()
        for (index, milestone) in goal.milestones.enumerated() {
            var items = [Item]()
            for (position, task) in milestone.tasks.enumerated() {
                let key: Item.ID
                if let id = task.id {
                    guard !id.isEmpty, seen.insert(id).inserted else { return nil }
                    key = .link(id)
                } else {
                    key = .position(position)
                }
                items.append(Item(id: key, step: task))
            }
            guard !items.isEmpty, milestone.done == items.filter({ $0.step.status == "done" }).count else {
                return nil
            }
            stages.append(Stage(id: index, milestone: milestone, items: items))
        }
        let links = stages.flatMap(\.items)
        guard !links.isEmpty, links.count == goal.total,
              goal.done == stages.reduce(0, { $0 + $1.milestone.done }) else { return nil }
        self.stages = stages
        done = goal.done
        total = goal.total
        tested = links.filter { $0.testedRevision != nil }.count
        running = links.filter(\.running).count
        missing = links.filter(\.missing).count
    }
}
