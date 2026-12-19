import Foundation

/// A message sent from this phone that the PC has not shown back yet.
public struct PendingMessage: Equatable, Sendable {
    public var localID: String
    public var text: String
    /// Phone clock, ms.
    public var sentAt: Int64
    /// How many lines from the owner with this exact text the chat had when it was sent.
    public var baseline: Int

    public init(localID: String, text: String, sentAt: Int64, baseline: Int) {
        self.localID = localID
        self.text = text
        self.sentAt = sentAt
        self.baseline = baseline
    }
}

/// Everything the screens show, changed only by `AppReducer.reduce`.
public struct AppState: Equatable, Sendable {
    public enum Connection: Equatable, Sendable {
        case connecting
        case online
        case offline(String)
        /// The PC refuses the key or the phone app is switched off there.
        case refused(String)
    }

    public var connection: Connection = .connecting
    public var snapshot: JarvisState?
    public var openChat: ChatID?
    public var detail: TeamDetail?
    public var pending: [ChatID: [PendingMessage]] = [:]
    public var failures = 0

    public init() {}

    public var rows: [ChatRow] { snapshot.map(Present.chatRows) ?? [] }
    public var urgentNeeds: [Need] { snapshot.map(Present.urgentNeeds) ?? [] }

    public func lines(for chat: ChatID) -> [ThreadLine] {
        Present.lines(for: chat, state: snapshot, detail: detail, pending: pending[chat] ?? [])
    }

    /// The team chat is open but its messages have not arrived yet.
    public func isLoading(_ chat: ChatID) -> Bool {
        guard case .team(let id) = chat else { return snapshot == nil }
        return detail?.id != id
    }

    /// Approvals shown inside a team's chat.
    public func permissions(for chat: ChatID) -> [Permission] {
        guard case .team(let id) = chat, let detail, detail.id == id else { return [] }
        return detail.perms
    }

    /// The team id behind a chat; Jarvis has its own team on the PC.
    public func teamID(for chat: ChatID) -> String? {
        switch chat {
        case .jarvis: return snapshot?.jarvisTeam
        case .team(let id): return id
        }
    }
}

public enum AppAction: Equatable, Sendable {
    /// `at` is the phone's clock in ms when the answer arrived.
    case stateLoaded(JarvisState, at: Int64)
    case stateFailed(JarvisError)
    case detailLoaded(TeamDetail, at: Int64)
    case openChat(ChatID)
    case closeChat(ChatID)
    case sendStarted(ChatID, text: String, localID: String, at: Int64)
    case sendFailed(ChatID, localID: String)
    /// The owner answered an approval; hide it right away.
    case decided(permissionID: String)
    case unpaired
}

/// Work the app does after a state change.
public enum Effect: Equatable, Sendable {
    case markRead(team: String)
    case fetchDetail(team: String)
}

public enum AppReducer {
    /// A sent line stays shown as pending at most this long if the PC never echoes it.
    public static let pendingLifetimeMs: Int64 = 60_000

    public static func reduce(_ s: inout AppState, _ action: AppAction, automaticReads: Bool = true) -> [Effect] {
        switch action {
        case .stateLoaded(let snap, let at):
            s.snapshot = snap
            s.connection = .online
            s.failures = 0
            reconcile(&s, chat: .jarvis, at: at)
            if let open = s.openChat, case .team = open, s.detail != nil {
                reconcile(&s, chat: open, at: at)
            }
            return automaticReads ? markOpenChatRead(&s) : []

        case .stateFailed(let err):
            s.failures += 1
            switch err {
            case .unauthorized, .switchedOff:
                s.connection = .refused(err.message)
            default:
                // One missed poll is not worth a red banner; two in a row, or nothing shown yet, is.
                if s.failures >= 2 || s.snapshot == nil {
                    s.connection = .offline(err.message)
                }
            }
            return []

        case .detailLoaded(let d, let at):
            guard s.openChat == .team(d.id) else { return [] }
            s.detail = d
            reconcile(&s, chat: .team(d.id), at: at)
            return []

        case .openChat(let chat):
            if s.openChat != chat { s.detail = nil }
            s.openChat = chat
            var effects: [Effect] = []
            if case .team(let id) = chat { effects.append(.fetchDetail(team: id)) }
            return automaticReads ? effects + markOpenChatRead(&s) : effects

        case .closeChat(let chat):
            guard s.openChat == chat else { return [] }
            s.openChat = nil
            s.detail = nil
            return []

        case .sendStarted(let chat, let text, let localID, let at):
            let baseline = ownerLines(s, chat: chat, text: text)
            s.pending[chat, default: []].append(PendingMessage(localID: localID, text: text, sentAt: at, baseline: baseline))
            return []

        case .sendFailed(let chat, let localID):
            s.pending[chat]?.removeAll { $0.localID == localID }
            return []

        case .decided(let id):
            s.snapshot?.needs.removeAll { $0.permission?.id == id }
            s.detail?.perms.removeAll { $0.id == id }
            return []

        case .unpaired:
            s = AppState()
            return []
        }
    }

    /// Messages that arrive while a chat is open count as read.
    static func markOpenChatRead(_ s: inout AppState) -> [Effect] {
        guard let chat = s.openChat, let team = s.teamID(for: chat),
              let i = s.snapshot?.teams.firstIndex(where: { $0.id == team }),
              let unread = s.snapshot?.teams[i].unread, unread > 0
        else { return [] }
        s.snapshot?.teams[i].unread = 0
        s.snapshot?.needs.removeAll { $0.kind == .reply && $0.team == team }
        return [.markRead(team: team)]
    }

    /// Drops pending lines the PC now shows, and ones that are too old to still be in flight.
    static func reconcile(_ s: inout AppState, chat: ChatID, at now: Int64) {
        guard var list = s.pending[chat], !list.isEmpty else { return }
        list.removeAll { p in
            ownerLines(s, chat: chat, text: p.text) > p.baseline || now - p.sentAt > pendingLifetimeMs
        }
        s.pending[chat] = list.isEmpty ? nil : list
    }

    static func ownerLines(_ s: AppState, chat: ChatID, text: String) -> Int {
        Present.lines(for: chat, state: s.snapshot, detail: s.detail)
            .filter { $0.isMine && $0.text.trimmingCharacters(in: .whitespacesAndNewlines) == text }
            .count
    }
}
