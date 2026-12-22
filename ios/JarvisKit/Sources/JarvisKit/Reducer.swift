import Foundation

/// A message sent from this phone that the PC has not shown back yet.
public struct PendingMessage: Equatable, Sendable {
    public var localID: String
    public var text: String
    /// Phone clock, ms.
    public var sentAt: Int64
    /// Matching rows already accounted for when an older host has no message IDs.
    public var baseline: Int
    fileprivate var knownOwnerIDs: Set<String>?
    fileprivate enum Receipt: Equatable, Sendable {
        case waiting
        case message(String)
        case legacy
    }
    fileprivate var receipt: Receipt = .legacy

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

    /// The snapshot without agents that only wait for a decision. The open
    /// conversation's activity comes from its members.
    public var current: JarvisState? {
        guard var state = snapshot else { return nil }
        state.teams = state.teams.map { team in
            if let detail, detail.id == team.id { return team.following(detail) }
            return team.settled
        }
        return state
    }

    public var rows: [ChatRow] { current.map(Present.chatRows) ?? [] }
    public var threads: [ChatRow] { current.map(Present.threads) ?? [] }
    public var threadGroups: [ThreadGroup] { current.map(Present.threadGroups) ?? [] }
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
    case sendStarted(ChatID, text: String, localID: String, at: Int64, awaitingReceipt: Bool = false)
    case sendAcknowledged(ChatID, localID: String, messageID: String?, at: Int64)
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

        case .sendStarted(let chat, let text, let localID, let at, let awaitingReceipt):
            let rows = ownerRows(s, chat: chat)
            let baseline = rows.filter { $0.text == text }.count
            var pending = PendingMessage(localID: localID, text: text, sentAt: at, baseline: baseline)
            pending.knownOwnerIDs = identified(rows)
            pending.receipt = awaitingReceipt ? .waiting : .legacy
            s.pending[chat, default: []].append(pending)
            return []

        case .sendAcknowledged(let chat, let localID, let messageID, let at):
            guard var list = s.pending[chat],
                  let index = list.firstIndex(where: { $0.localID == localID && $0.receipt == .waiting })
            else { return [] }
            if let messageID, !messageID.isEmpty {
                list[index].receipt = .message(messageID)
            } else {
                list[index].receipt = .legacy
            }
            s.pending[chat] = list
            // A refresh may have delivered the row before the POST returned.
            reconcile(&s, chat: chat, at: at)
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

    // The host returns a rolling window. A fresh row can replace an older
    // identical one without increasing the count. One row resolves one send.
    static func reconcile(_ s: inout AppState, chat: ChatID, at now: Int64) {
        guard let list = s.pending[chat], !list.isEmpty else { return }
        let rows = ownerRows(s, chat: chat)
        let current = list.allSatisfy { $0.knownOwnerIDs != nil } ? identified(rows) : nil
        let reserved = Set(list.compactMap { pending -> String? in
            if case .message(let id) = pending.receipt { return id }
            return nil
        })
        var claimed = Set<String>()
        var counted: [String: Int] = [:]
        var remaining: [PendingMessage] = []
        for var pending in list {
            let active = now - pending.sentAt <= pendingLifetimeMs
            switch pending.receipt {
            case .waiting:
                // A message with the same text can arrive from a different device.
                if active { remaining.append(pending) }
                continue
            case .message(let id):
                if active && !rows.contains(where: { $0.id == id }) { remaining.append(pending) }
                continue
            case .legacy: break
            }
            let text = pending.text
            let matching = rows.filter { $0.text == text && $0.id.map(reserved.contains) != true }
            if let current, let known = pending.knownOwnerIDs {
                if let id = matching.compactMap({ $0.id }).first(where: { !known.contains($0) && !claimed.contains($0) }) {
                    claimed.insert(id)
                    continue
                }
                // Remember all visible IDs, including rows that could be edited later.
                pending.knownOwnerIDs = known.union(current)
            } else {
                // Older hosts offer only counts. Do not spend one new occurrence
                // twice, even if a subsequent refresh returns the same window.
                let used = max(pending.baseline, counted[text, default: 0])
                if used < matching.count {
                    counted[text] = used + 1
                    continue
                }
                pending.knownOwnerIDs = nil
            }
            if active {
                pending.baseline = max(pending.baseline, matching.count)
                remaining.append(pending)
            }
        }
        s.pending[chat] = remaining.isEmpty ? nil : remaining
    }

    private typealias OwnerRow = (id: String?, text: String)

    private static func ownerRows(_ s: AppState, chat: ChatID) -> [OwnerRow] {
        Present.lines(for: chat, state: s.snapshot, detail: s.detail)
            .filter(\.isMine)
            .map { ($0.messageID, $0.text.trimmingCharacters(in: .whitespacesAndNewlines)) }
    }

    private static func identified(_ rows: [OwnerRow]) -> Set<String>? {
        let ids = rows.compactMap { $0.id }
        guard ids.count == rows.count, !ids.contains("") else { return nil }
        return Set(ids)
    }
}
