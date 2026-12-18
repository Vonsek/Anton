import ActivityKit
import Foundation
import JarvisKit
import Observation
import WidgetKit

@MainActor @Observable
final class StatusPublisher {
    private static let key = "publicStatusEnabled"
    private(set) var enabled = UserDefaults.standard.bool(forKey: key)
    private(set) var error: String?
    private var last: PublicStatus?

    func setEnabled(_ value: Bool) {
        enabled = value
        UserDefaults.standard.set(value, forKey: Self.key)
        last = nil
        error = nil
        guard !value else { return }
        if let file = StatusAttributes.file, FileManager.default.fileExists(atPath: file.path) {
            do {
                try FileManager.default.removeItem(at: file)
            } catch {
                self.error = "Kunde inte rensa widgetens senaste avläsning."
            }
        }
        WidgetCenter.shared.reloadTimelines(ofKind: StatusAttributes.kind)
        for activity in Activity<StatusAttributes>.activities {
            Task { await activity.end(nil, dismissalPolicy: .immediate) }
        }
    }

    func publish(_ snapshot: JarvisState) {
        guard enabled else { return }
        let status = PublicStatus(snapshot, at: .now)
        if let last, last.working == status.working, last.needs == status.needs,
           status.at.timeIntervalSince(last.at) < 60 { return }
        guard let file = StatusAttributes.file else {
            error = "Appens signering saknar delad lagring för widgeten."
            return
        }
        do {
            try JSONEncoder().encode(status).write(to: file, options: .atomic)
            last = status
            error = nil
            WidgetCenter.shared.reloadTimelines(ofKind: StatusAttributes.kind)
            let content = ActivityContent(state: status, staleDate: status.at.addingTimeInterval(90))
            let existing = Activity<StatusAttributes>.activities
            if status.working == 0 && status.needs == 0 {
                for activity in existing { Task { await activity.end(content, dismissalPolicy: .immediate) } }
            } else if let activity = existing.first {
                Task { await activity.update(content) }
            } else if ActivityAuthorizationInfo().areActivitiesEnabled {
                _ = try Activity.request(attributes: StatusAttributes(), content: content, pushType: nil)
            }
        } catch {
            self.error = "Kunde inte uppdatera status. \(error.localizedDescription)"
        }
    }
}
