import Foundation

/// One row in the chat list.
public struct ChatRow: Identifiable, Equatable, Sendable {
    public var id: ChatID
    public var name: String
    /// The latest line. When it was written follows the PC clock.
    public var last: ChatLine?
    public var unread: Int
    /// working, waiting, error, idle, paused, offline or "off" for a team that is not started.
    /// Nil for Jarvis.
    public var status: String?
    public var busy: Bool
    public var isJarvis: Bool
    public var isThread = false
    public var project: String? = nil
    public var activity: String? = nil
    public var live: LiveActivity? = nil
}

/// Threads that work in the same project folder.
public struct ThreadGroup: Identifiable, Equatable, Sendable {
    /// Nil for the threads without a project.
    public let project: String?
    public var rows: [ChatRow]
    public var id: String { project ?? "" }
}

/// One bubble in a chat.
public struct ThreadLine: Identifiable, Equatable, Sendable {
    public var id: String
    public var sender: String
    public var text: String
    public var at: Int64
    public var isMine: Bool
    /// Sent from this phone but not yet seen in the PC's answer.
    public var isPending: Bool
    public var messageID: String? = nil
    var linked: String? = nil

    /// What the chat shows. `text` is for speech, copies, quotes and edits.
    public var shown: String { linked ?? text }
}

extension TeamSummary {
    /// The host's summary also counts a member that waits for approval. The
    /// members show who really works, and those are the ones Stop can interrupt.
    func following(_ detail: TeamDetail) -> TeamSummary {
        guard !detail.members.isEmpty else { return settled }
        let active = detail.members.filter { $0.status == "working" }
        let lead = active.first { $0.isLead || isThread }
        var team = self
        team.working = active.count
        team.members = detail.members.count
        team.leadBusy = lead != nil
        team.quickAnswering = quickAnswering && !active.isEmpty
        team.activity = ([lead].compactMap { $0 } + active).lazy.compactMap { Present.nonEmpty($0.activity) }.first
        let now = detail.live ?? live
        team.live = active.isEmpty || now?.waiting == true ? nil : now
        return team
    }

    /// The approval card already says what an agent waits for. It is not work.
    var settled: TeamSummary {
        guard live?.waiting == true else { return self }
        var team = self
        team.live = nil
        team.leadBusy = false
        team.working = max(0, working - 1)
        team.activity = nil
        return team
    }
}

public enum Present {
    /// Anton first, then the host's other conversations. The screens translate the rest.
    public static func chatRows(_ s: JarvisState) -> [ChatRow] {
        let j = s.jarvisSummary
        var rows = [ChatRow(
            id: .jarvis, name: "Anton", last: s.jarvis.last, unread: j?.unread ?? 0,
            status: nil, busy: j?.isThinking == true || j?.live != nil, isJarvis: true, activity: nonEmpty(j?.activity),
            live: j?.live
        )]
        for t in s.teams where !t.isJarvis {
            rows.append(ChatRow(
                id: .team(t.id), name: t.name, last: t.last, unread: t.unread,
                status: t.launched ? t.status : "off", busy: t.isThinking || t.live != nil, isJarvis: false,
                isThread: t.isThread, project: nonEmpty(t.project), activity: nonEmpty(t.activity), live: t.live
            ))
        }
        return rows
    }

    /// Latest activity first. An empty thread was just created, so it leads the list.
    public static func threads(_ s: JarvisState) -> [ChatRow] {
        chatRows(s).filter(\.isThread).sorted { ($0.last?.at ?? .max) > ($1.last?.at ?? .max) }
    }

    /// Threads without a project first, then the project with the latest activity.
    // ponytail: the host sends the folder's name only, so two folders with one name share a group.
    public static func threadGroups(_ s: JarvisState) -> [ThreadGroup] {
        var groups = [ThreadGroup]()
        for row in threads(s) {
            if let i = groups.firstIndex(where: { $0.project == row.project }) {
                groups[i].rows.append(row)
            } else {
                groups.append(ThreadGroup(project: row.project, rows: [row]))
            }
        }
        return groups.filter { $0.project == nil } + groups.filter { $0.project != nil }
    }

    /// Only what needs an action. Replies show up as unread chats instead.
    public static func urgentNeeds(_ s: JarvisState) -> [Need] {
        s.needs.filter { $0.kind == .approve || $0.kind == .fix || $0.kind == .paused }
    }

    /// The lines of one chat. A team chat shows what the owner sent the lead and what was sent
    /// to the owner, like the web page.
    static func visibleMessages(for chat: ChatID, state: JarvisState?, detail: TeamDetail?) -> ArraySlice<ChatLine> {
        let source: [ChatLine]
        switch chat {
        case .jarvis:
            source = state?.jarvis ?? []
        case .team(let id):
            if let detail, detail.id == id {
                let lead = detail.members.first(where: { $0.isLead && !$0.name.isEmpty })?.name ?? "lead"
                // A thread has no lead. Its only member is Anton.
                let direct = state?.team(id)?.isThread == true
                source = detail.messages.filter {
                    ($0.isFromOwner && (direct || $0.to == lead || $0.to == "lead")) || $0.to == ownerName
                        || (direct && ["discord", briefSender].contains($0.from))
                }
            } else {
                source = []
            }
        }
        return source.suffix(60)
    }

    public static func lines(for chat: ChatID, state: JarvisState?, detail: TeamDetail?, pending: [PendingMessage] = []) -> [ThreadLine] {
        var seen: [String: Int] = [:]
        var out: [ThreadLine] = visibleMessages(for: chat, state: state, detail: detail).map { m in
            let base = "\(m.at)-\(m.from)"
            let n = seen[base, default: 0]
            seen[base] = n + 1
            return ThreadLine(id: m.id ?? "\(base)-\(n)", sender: senderName(m.from, chat: chat), text: m.text, at: m.at,
                              isMine: m.isFromOwner, isPending: false, messageID: m.id, linked: m.isFromOwner ? nil : m.linked)
        }
        for p in pending {
            out.append(ThreadLine(id: "pending-\(p.localID)", sender: "Du", text: p.text, at: p.sentAt, isMine: true, isPending: true))
        }
        return out
    }

    public static func senderName(_ from: String, chat: ChatID) -> String {
        switch from {
        case ownerName: return "Du"
        case "lead": return chat == .jarvis ? "Anton" : "Lead"
        default: return from
        }
    }

    public static func title(for chat: ChatID, state: JarvisState?, detail: TeamDetail?) -> String {
        switch chat {
        case .jarvis: return "Anton"
        case .team(let id): return state?.team(id)?.name ?? (detail?.id == id ? detail?.name : nil) ?? ""
        }
    }

    public static func isBusy(_ chat: ChatID, state: JarvisState?) -> Bool {
        switch chat {
        case .jarvis: return state?.jarvisSummary?.isThinking ?? false
        case .team(let id): return state?.team(id)?.isThinking ?? false
        }
    }

    /// A team that is not started. A thread starts with its next message.
    public static func isStopped(_ chat: ChatID, state: JarvisState?) -> Bool {
        guard case .team(let id) = chat, let t = state?.team(id) else { return false }
        return !t.launched && !t.isThread
    }

    /// Up to two letters from the name, for the round avatar.
    public static func initials(_ name: String) -> String {
        let letters = name.unicodeScalars.filter { CharacterSet.alphanumerics.contains($0) }
        let s = String(String.UnicodeScalarView(letters.prefix(2))).uppercased()
        return s.isEmpty ? "?" : s
    }

    public static func oneLine(_ text: String) -> String {
        text.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }.joined(separator: " ")
    }

    static func nonEmpty(_ s: String?) -> String? {
        guard let s, !s.trimmingCharacters(in: .whitespaces).isEmpty else { return nil }
        return s
    }
}
