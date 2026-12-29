import JarvisKit

/// Windows sends lifetime board counts separately from the rows in the
/// recent feed. A named goal can also link tasks from other projects.
struct ProjectBoard {
    enum Summary: Equatable {
        case reported(GoalProgress)
        case unavailable
        case inconsistent
    }
    let summary: Summary
    let open: [TaskItem]
    let recent: [TaskItem]

    init?(_ project: TeamDetail) {
        guard project.goal != nil || !project.tasks.isEmpty else { return nil }
        open = project.tasks.filter { $0.status != "done" }
        recent = project.tasks.filter { $0.status == "done" }
        guard let counts = project.goal else {
            summary = .unavailable
            return
        }
        // Check the host's partition without overflowing on malformed data.
        var remaining = counts.total
        for part in [counts.done, counts.working, counts.review, counts.planned] {
            guard part >= 0, part <= remaining else {
                summary = .inconsistent
                return
            }
            remaining -= part
        }
        guard remaining == 0, recent.count <= counts.done,
              open.count <= counts.total - counts.done else {
            summary = .inconsistent
            return
        }
        summary = .reported(counts)
    }
}
