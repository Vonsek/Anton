import AppKit
import JarvisKit
import UserNotifications

/// One local notification. An approval never shows what would be allowed.
struct Notice: Equatable {
    let id: String
    let chat: ChatID
    let title: String
    let body: String

    init(_ need: Need, in snapshot: JarvisState, words: Words, previews: Bool) {
        id = need.id
        chat = need.team == snapshot.jarvisTeam ? .jarvis : .team(need.team)
        let detail = previews ? Present.oneLine(need.detail) : ""
        title = previews ? words.title(chat, in: snapshot) : "Anton"
        switch need.kind {
        case .approve: body = words("Waiting for approval")
        case .fix: body = detail.isEmpty ? words("Needs your attention") : words.host(detail)
        case .paused: body = words("Paused")
        default: body = detail.isEmpty ? words("New reply") : detail
        }
    }
}

/// Notification Center and the Dock. Neither exists in a test process.
@MainActor
protocol NoticeBoard {
    func ask() async -> Bool
    /// False when the owner has chosen never to show previews on this Mac.
    func previews() async -> Bool
    func show(_ notice: Notice) async
    func remove(_ ids: [String])
    func badge(_ count: Int)
}

/// Decides what is new since the last look.
@MainActor
final class Attention: ObservableObject {
    static let setting = "notifications"
    @Published private(set) var denied = false
    private let board: NoticeBoard
    private let defaults: UserDefaults
    private var connection: UUID?
    private var seen = Set<String>()
    private var shown = Set<String>()

    init(board: NoticeBoard, defaults: UserDefaults = .standard) {
        self.board = board
        self.defaults = defaults
    }

    func ask() {
        // The question can stay unanswered, so nothing waits for it.
        Task { denied = !(await board.ask()) }
    }

    /// Everything that already waits at the first look, or arrives while the
    /// owner looks at Anton, only counts in the Dock.
    func update(_ model: Workspace, watching: Bool, words: Words) async {
        guard model.paired, let snapshot = model.state.snapshot else {
            if connection != nil && !model.paired { forget() }
            return
        }
        let first = connection != model.connectionID
        if first {
            forget()
            connection = model.connectionID
            if defaults.bool(forKey: Self.setting) { ask() }
        }
        let needs = snapshot.needs.filter { $0.kind != .unknown }
        board.badge(needs.count)
        let answered = shown.subtracting(needs.map(\.id))
        if !answered.isEmpty {
            board.remove(Array(answered))
            shown.subtract(answered)
        }
        // The host's time separates a new reply from the one already announced.
        let fresh = needs.filter { seen.insert("\($0.id)@\($0.at)").inserted }
        guard !first, !watching, !fresh.isEmpty, defaults.bool(forKey: Self.setting) else { return }
        let previews = await board.previews()
        for need in fresh {
            shown.insert(need.id)
            await board.show(Notice(need, in: snapshot, words: words, previews: previews))
        }
    }

    private func forget() {
        connection = nil
        seen = []
        board.badge(0)
        if !shown.isEmpty { board.remove(Array(shown)) }
        shown = []
    }
}

struct MacNotices: NoticeBoard {
    private var center: UNUserNotificationCenter { .current() }

    func ask() async -> Bool {
        (try? await center.requestAuthorization(options: [.alert, .sound, .badge])) ?? false
    }

    // macOS hides the text on a locked screen when previews need an unlocked Mac.
    func previews() async -> Bool {
        await center.notificationSettings().showPreviewsSetting != .never
    }

    func show(_ notice: Notice) async {
        let content = UNMutableNotificationContent()
        content.title = notice.title
        content.body = notice.body
        content.sound = .default
        content.threadIdentifier = notice.chat.teamID ?? ""
        if let team = notice.chat.teamID { content.userInfo["team"] = team }
        try? await center.add(UNNotificationRequest(identifier: notice.id, content: content, trigger: nil))
    }

    func remove(_ ids: [String]) { center.removeDeliveredNotifications(withIdentifiers: ids) }

    func badge(_ count: Int) { NSApp.dockTile.badgeLabel = count > 0 ? "\(count)" : nil }
}
