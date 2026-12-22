import BackgroundTasks
import Foundation
import JarvisKit
import Observation
import UserNotifications

/// Local notifications after a background check. The text names the conversation
/// and what it needs, never the message itself.
@MainActor @Observable
final class AttentionNotifier {
    static let task = "org.antonlocal.app.refresh"
    private static let key = "attentionEnabled"
    private static let ledgerKey = "attentionSeen.v1"
    private(set) var enabled = UserDefaults.standard.bool(forKey: AttentionNotifier.key)
    private(set) var denied = false
    @ObservationIgnored private var ledger = AttentionLedger()
    @ObservationIgnored private let taps = NotificationTaps()

    init() {
        UNUserNotificationCenter.current().delegate = taps
        if let data = UserDefaults.standard.data(forKey: AttentionNotifier.ledgerKey),
           let saved = try? JSONDecoder().decode(AttentionLedger.self, from: data) {
            ledger = saved
        }
    }

    func setEnabled(_ value: Bool) async {
        denied = false
        var allowed = value
        if value {
            allowed = (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])) ?? false
            denied = !allowed
        }
        enabled = allowed
        UserDefaults.standard.set(allowed, forKey: AttentionNotifier.key)
        if !allowed { BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: AttentionNotifier.task) }
    }

    func schedule() {
        guard enabled else { return }
        let request = BGAppRefreshTaskRequest(identifier: AttentionNotifier.task)
        request.earliestBeginDate = Date(timeIntervalSinceNow: 15 * 60)
        do { try BGTaskScheduler.shared.submit(request) }
        catch { NSLog("Anton could not schedule a background check.") }
    }

    func see(_ snapshot: JarvisState) {
        let before = ledger
        ledger.see(snapshot)
        if ledger != before { save() }
    }

    func notify(_ snapshot: JarvisState, words: Words) async {
        let fresh = ledger.take(snapshot)
        save()
        for need in fresh {
            let content = UNMutableNotificationContent()
            let chat: ChatID = need.team == snapshot.jarvisTeam ? .jarvis : .team(need.team)
            content.title = words.title(chat, in: snapshot)
            switch need.kind {
            case .approve: content.body = words("Waiting for approval")
            case .fix: content.body = words("Needs your attention")
            default: content.body = words("New reply")
            }
            content.sound = .default
            content.threadIdentifier = need.team
            if let team = chat.teamID { content.userInfo = ["team": team] }
            let request = UNNotificationRequest(identifier: need.id, content: content, trigger: nil)
            try? await UNUserNotificationCenter.current().add(request)
        }
    }

    func forget() {
        ledger = AttentionLedger()
        UserDefaults.standard.removeObject(forKey: AttentionNotifier.ledgerKey)
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
        BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: AttentionNotifier.task)
    }

    private func save() {
        UserDefaults.standard.set(try? JSONEncoder().encode(ledger), forKey: AttentionNotifier.ledgerKey)
    }
}

/// A tapped notification opens its conversation, also after a cold start.
private final class NotificationTaps: NSObject, UNUserNotificationCenterDelegate {
    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
                                withCompletionHandler completionHandler: @escaping () -> Void) {
        let team = response.notification.request.content.userInfo["team"] as? String
        Task { @MainActor in
            ShortcutNavigation.shared.route.request(team.map { ChatID.team($0) } ?? .jarvis)
        }
        completionHandler()
    }
}
