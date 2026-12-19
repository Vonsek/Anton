import Foundation

/// One row in the chat list.
public struct ChatRow: Identifiable, Equatable, Sendable {
    public var id: ChatID
    public var name: String
    public var preview: String
    /// When the last line was written (PC clock, ms), if any.
    public var time: Int64?
    public var unread: Int
    /// working, waiting, error, idle, paused, offline or "off" for a team that is not started.
    /// Nil for Jarvis.
    public var status: String?
    public var busy: Bool
    public var isJarvis: Bool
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
}

public enum Present {
    public static let jarvisSubtitle = "Fråga, be om något eller ge en idé"

    /// Jarvis first, then each team's lead, like the web page.
    public static func chatRows(_ s: JarvisState) -> [ChatRow] {
        let j = s.jarvisSummary
        let jl = s.jarvis.last
        var rows = [ChatRow(
            id: .jarvis, name: "Anton",
            preview: preview(busy: j?.leadBusy ?? false, last: jl, fallback: jarvisSubtitle),
            time: jl?.at, unread: j?.unread ?? 0, status: nil, busy: j?.leadBusy ?? false, isJarvis: true
        )]
        for t in s.teams where !t.isJarvis {
            let sub: String
            if t.launched {
                sub = nonEmpty(t.activity) ?? nonEmpty(t.headline) ?? "Lead"
            } else {
                sub = "Avstängt"
            }
            rows.append(ChatRow(
                id: .team(t.id), name: t.name,
                preview: preview(busy: t.leadBusy, last: t.last, fallback: sub),
                time: t.last?.at, unread: t.unread, status: t.launched ? t.status : "off",
                busy: t.leadBusy, isJarvis: false
            ))
        }
        return rows
    }

    static func preview(busy: Bool, last: ChatLine?, fallback: String) -> String {
        if busy { return "Tänker…" }
        guard let last else { return fallback }
        return (last.isFromOwner ? "Du: " : "") + oneLine(last.text)
    }

    /// Only what needs a yes or no; replies show up as unread chats instead.
    public static func urgentNeeds(_ s: JarvisState) -> [Need] {
        s.needs.filter { $0.kind == .approve || $0.kind == .fix }
    }

    /// The lines of one chat. A team chat shows what the owner sent the lead and what was sent
    /// to the owner, like the web page.
    public static func lines(for chat: ChatID, state: JarvisState?, detail: TeamDetail?, pending: [PendingMessage] = []) -> [ThreadLine] {
        let source: [ChatLine]
        switch chat {
        case .jarvis:
            source = state?.jarvis ?? []
        case .team(let id):
            if let detail, detail.id == id {
                let lead = detail.members.first(where: { $0.isLead && !$0.name.isEmpty })?.name ?? "lead"
                source = detail.messages.filter {
                    ($0.isFromOwner && ($0.to == lead || $0.to == "lead")) || $0.to == ownerName
                }
            } else {
                source = []
            }
        }
        var seen: [String: Int] = [:]
        var out: [ThreadLine] = source.suffix(60).map { m in
            let base = "\(m.at)-\(m.from)"
            let n = seen[base, default: 0]
            seen[base] = n + 1
            return ThreadLine(id: m.id ?? "\(base)-\(n)", sender: senderName(m.from, chat: chat), text: m.text, at: m.at,
                              isMine: m.isFromOwner, isPending: false, messageID: m.id)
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

    /// The line under the chat's name.
    public static func status(for chat: ChatID, state: JarvisState?) -> String {
        switch chat {
        case .jarvis:
            return "Din assistent för alla trådar"
        case .team(let id):
            guard let t = state?.team(id) else { return "" }
            if !t.launched { return "Avstängt" }
            if t.working > 0 {
                let act = nonEmpty(t.activity).map { " · \($0)" } ?? ""
                return "\(t.working) av \(t.members) jobbar\(act)"
            }
            return "Lead lyssnar"
        }
    }

    public static func isBusy(_ chat: ChatID, state: JarvisState?) -> Bool {
        switch chat {
        case .jarvis: return state?.jarvisSummary?.leadBusy ?? false
        case .team(let id): return state?.team(id)?.leadBusy ?? false
        }
    }

    /// A team that is not started: what the owner writes waits until it starts.
    public static func isStopped(_ chat: ChatID, state: JarvisState?) -> Bool {
        guard case .team(let id) = chat, let t = state?.team(id) else { return false }
        return !t.launched
    }

    /// "nyss", "5 min", "3 h", "2 d".
    public static func ago(_ at: Int64, now: Int64) -> String {
        let s = max(0, (now - at) / 1000)
        if s < 60 { return "nyss" }
        if s < 3600 { return "\(s / 60) min" }
        if s < 86400 { return "\(s / 3600) h" }
        return "\(s / 86400) d"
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
