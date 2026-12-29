import Foundation

/// The sender name the desktop uses for the owner.
public let ownerName = "user"
/// A brief from the main chat, shown at the top of the thread it started.
public let briefSender = "@anton"
/// The host's placeholder until the first message names a thread.
public let untitledThread = "Ny tråd"

/// Decoding is lenient on purpose: a field the desktop adds, drops or sends as null must not
/// break the whole screen, so every field falls back to a sensible default.
extension KeyedDecodingContainer {
    func value<T: Decodable>(_ key: Key, _ fallback: T) -> T {
        (try? decodeIfPresent(T.self, forKey: key)) ?? fallback
    }
}

public enum JarvisJSON {
    public static var decoder: JSONDecoder {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }

    public static var encoder: JSONEncoder {
        let e = JSONEncoder()
        e.outputFormatting = [.sortedKeys]
        return e
    }
}

public struct SavedNote: Decodable, Hashable, Identifiable, Sendable {
    public let id: String
    public let text: String
    public let replaced: String?
    public let removed: Bool
    public let mapSource: Bool?
}

private struct SavedEntry: Decodable {
    let note: SavedNote?

    init(from decoder: Decoder) throws {
        do { note = try SavedNote(from: decoder) }
        catch is DecodingError { note = nil }
    }
}

/// One line in a chat: `{"from", "to", "text", "at"}`. The chat list preview has no `to`.
public struct ChatLine: Decodable, Equatable, Hashable, Sendable {
    public var id: String?
    public var from: String
    public var to: String?
    public var text: String
    /// The same text with its links to other chats. The host sends it only when there are any.
    public var linked: String?
    public var saved: [SavedNote] = []
    /// Milliseconds since 1970 on the PC's clock.
    public var at: Int64

    public init(from: String, to: String? = nil, text: String, at: Int64) {
        self.from = from
        self.to = to
        self.text = text
        self.at = at
    }

    enum CodingKeys: String, CodingKey { case id, from, to, text, linked, at, saved }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id)
        from = c.value(.from, "")
        to = c.value(.to, nil as String?)
        text = c.value(.text, "")
        linked = c.value(.linked, nil as String?)
        saved = c.value(.saved, [] as [SavedEntry]).compactMap(\.note)
        at = c.value(.at, 0)
    }

    public var isFromOwner: Bool { from == ownerName }
}

/// A tool call waiting for a yes or no: `perm_json` in mobile.rs.
public struct Permission: Decodable, Equatable, Hashable, Identifiable, Sendable {
    public var id: String
    public var team: String
    public var member: String
    public var tool: String
    public var detail: String
    /// The whole request when `detail` is only a short heading.
    public var full: String?
    public var at: Int64

    /// The heading alone does not say everything that would be allowed. Hosts
    /// without `full` cut a long heading and end it with an ellipsis.
    public var needsOpening: Bool { full != nil || detail.hasSuffix("…") }

    /// Text without anything hidden. The host escapes `full` the same way, but
    /// sends a short request only as `detail`.
    public static func visible(_ text: String) -> String {
        var out = String.UnicodeScalarView()
        for scalar in text.unicodeScalars {
            switch scalar.value {
            case 0xA: out.append(scalar)
            case 0..<0x20, 0x7F...0x9F, 0xAD, 0x61C, 0x180E, 0x200B...0x200F, 0x2028...0x202E, 0x2060...0x206F, 0xFEFF, 0xE0000...0xE007F:
                let code = String(scalar.value, radix: 16)
                out.append(contentsOf: ("\\u" + String(repeating: "0", count: max(0, 4 - code.count)) + code).unicodeScalars)
            default: out.append(scalar)
            }
        }
        return String(out)
    }

    public init(id: String, team: String, member: String, tool: String, detail: String, full: String? = nil, at: Int64) {
        self.id = id
        self.team = team
        self.member = member
        self.tool = tool
        self.detail = detail
        self.full = full
        self.at = at
    }

    enum CodingKeys: String, CodingKey { case id, team, member, tool, detail, full, at }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = c.value(.id, "")
        team = c.value(.team, "")
        member = c.value(.member, "")
        tool = c.value(.tool, "")
        detail = c.value(.detail, "")
        // An unreadable request must never look like a complete short one.
        full = try c.decodeIfPresent(String.self, forKey: .full)
        at = c.value(.at, 0)
    }
}

/// Something that needs the owner: an approval, an agent that stopped, or an unread reply.
public struct Need: Decodable, Equatable, Identifiable, Sendable {
    public enum Kind: String, Sendable {
        case approve, fix, paused, reply, unknown
    }

    public var kind: Kind
    public var interrupted: Bool
    public var team: String
    public var teamName: String
    public var permission: Permission?
    public var member: String
    public var memberName: String
    public var from: String
    public var detail: String
    public var count: Int
    public var at: Int64

    public var id: String {
        switch kind {
        case .approve: return "approve-\(permission?.id ?? "")"
        case .fix: return "fix-\(member)"
        case .paused: return "paused-\(member)"
        case .reply: return "reply-\(team)"
        case .unknown: return "unknown-\(team)-\(at)"
        }
    }

    enum CodingKeys: String, CodingKey {
        case kind, interrupted, team, teamName, perm, member, memberName, from, detail, count, at
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        kind = Kind(rawValue: c.value(.kind, "")) ?? .unknown
        // Older hosts omit the flag. An unreadable flag must not skip the review.
        interrupted = c.contains(.interrupted) && c.value(.interrupted, true)
        permission = c.value(.perm, nil as Permission?)
        team = c.value(.team, permission?.team ?? "")
        teamName = c.value(.teamName, "")
        member = c.value(.member, "")
        memberName = c.value(.memberName, "")
        from = c.value(.from, "")
        detail = c.value(.detail, "")
        count = c.value(.count, 0)
        at = c.value(.at, 0)
    }
}

/// The host already removed closed questions and flattened links for quoting.
public struct OwnerQuestion: Decodable, Hashable, Identifiable, Sendable {
    public struct Option: Decodable, Hashable, Sendable {
        public let label: String
        public let detail: String
    }

    public let id: String
    public let question: String
    public let options: [Option]
    public let recommended: Bool
    /// Zero when the original message has left the recent history window.
    public let at: Int64

    fileprivate var usable: Bool {
        let labels = options.map(\.label)
        return !id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !question.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (2...4).contains(labels.count) && Set(labels).count == labels.count
            && labels.allSatisfy { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }

    public func answer(_ option: Option) -> String? {
        guard usable, options.contains(option) else { return nil }
        return "> \(question)\n\n\(option.label)"
    }
}

/// A malformed option invalidates its whole question. Other questions stay actionable.
private struct QuestionEntry: Decodable {
    let question: OwnerQuestion?

    init(from decoder: Decoder) throws {
        do { question = try OwnerQuestion(from: decoder) }
        catch is DecodingError { question = nil }
    }
}

/// One team in `/api/state`.
public struct TeamSummary: Decodable, Equatable, Identifiable, Sendable {
    public var id: String
    public var name: String
    public var launched: Bool
    /// working, waiting, error, idle, paused or offline.
    public var status: String
    public var headline: String
    public var working: Int
    public var members: Int
    public var unread: Int
    /// This is the team behind the Jarvis chat.
    public var isJarvis: Bool
    public var activity: String?
    public var phase: String?
    public var last: ChatLine?
    /// The lead is in the middle of a turn: show that it is thinking.
    public var leadBusy: Bool
    /// A quick reply is being written beside the lead's turn.
    public var quickAnswering: Bool
    /// One of several conversations with Anton. Older hosts omit the field.
    public var thread: Bool?
    /// What the agent does now. Older hosts omit it, and an idle one has none.
    public var live: LiveActivity?
    /// The folder name of a thread that works in a project.
    public var project: String?
    public var asks: [OwnerQuestion]

    public var isThread: Bool { thread == true }
    public var isThinking: Bool { leadBusy || quickAnswering }
    public var hasLiveWork: Bool { live != nil || isThinking || working > 0 }
    public var isUntitledThread: Bool { isThread && name == untitledThread }

    enum CodingKeys: String, CodingKey {
        case id, name, launched, status, headline, working, members, unread, jarvis, activity, phase, last, leadBusy
        case quickAnswering, thread, project, live, asks
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = c.value(.id, "")
        name = c.value(.name, "")
        launched = c.value(.launched, false)
        status = c.value(.status, "offline")
        headline = c.value(.headline, "")
        working = c.value(.working, 0)
        members = c.value(.members, 0)
        unread = c.value(.unread, 0)
        isJarvis = c.value(.jarvis, false)
        activity = c.value(.activity, nil as String?)
        phase = c.value(.phase, nil as String?)
        last = c.value(.last, nil as ChatLine?)
        leadBusy = c.value(.leadBusy, false)
        quickAnswering = c.value(.quickAnswering, false)
        thread = c.value(.thread, nil as Bool?)
        project = c.value(.project, nil as String?)
        asks = c.value(.asks, [] as [QuestionEntry]).compactMap(\.question).filter(\.usable)
        live = c.value(.live, nil as LiveActivity?)
    }
}

public struct FeedItem: Decodable, Equatable, Sendable {
    public var teamName: String
    public var member: String
    public var kind: String
    public var text: String
    public var at: Int64

    enum CodingKeys: String, CodingKey { case teamName, member, kind, text, at }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        teamName = c.value(.teamName, "")
        member = c.value(.member, "")
        kind = c.value(.kind, "")
        text = c.value(.text, "")
        at = c.value(.at, 0)
    }
}

/// Optional owner controls on the Windows host. A capacity limit or an
/// automatic pause cannot be cleared with the owner's Resume button.
public struct HostResources: Decodable, Equatable, Sendable {
    public enum Mode: String, Decodable, Sendable { case quiet, balanced, performance }
    public enum Availability: Equatable, Sendable { case ready, waiting, paused }

    public let mode: Mode
    public let pausedHeavy: Bool
    public let pauseHeavyRequested: Bool
    public let admitHeavy: Bool

    public var availability: Availability {
        if pausedHeavy { return .paused }
        return pauseHeavyRequested || !admitHeavy ? .waiting : .ready
    }
}

/// A folder the owner already uses. A new thread can work in it.
public struct HostProject: Decodable, Equatable, Identifiable, Sendable {
    public var path: String
    public var name: String
    public var id: String { path }
}

/// `GET /api/state`: everything the chat list needs in one poll.
public struct JarvisState: Decodable, Equatable, Sendable {
    public var teams: [TeamSummary]
    /// IDs of archived threads, which are not in `teams`. Older hosts omit the list.
    public var archived: [String]?
    /// Older hosts omit the list.
    public var projects: [HostProject]
    public var needs: [Need]
    public var feed: [FeedItem]
    /// The owner's chat with Jarvis.
    public var jarvis: [ChatLine]
    public var jarvisTeam: String?
    public var supportsReadThrough: Bool
    public var resources: HostResources?
    public var firstName: String?
    public var now: Int64

    enum CodingKeys: String, CodingKey { case teams, archived, projects, needs, feed, jarvis, jarvisTeam, firstName, now, supportsReadThrough, resources }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        teams = c.value(.teams, [])
        archived = c.value(.archived, nil as [String]?)
        projects = c.value(.projects, [])
        needs = c.value(.needs, [])
        feed = c.value(.feed, [])
        jarvis = c.value(.jarvis, [])
        jarvisTeam = c.value(.jarvisTeam, nil as String?)
        supportsReadThrough = c.value(.supportsReadThrough, false)
        resources = c.value(.resources, nil as HostResources?)
        firstName = c.value(.firstName, nil as String?)
        now = c.value(.now, 0)
    }

    public var jarvisSummary: TeamSummary? { teams.first(where: { $0.isJarvis }) }

    public func team(_ id: String) -> TeamSummary? { teams.first(where: { $0.id == id }) }

    /// A host without parallel threads never sends the field, not even as false.
    public var supportsThreads: Bool { teams.contains { $0.thread != nil } }
}

public struct MemberInfo: Decodable, Equatable, Identifiable, Sendable {
    public var id: String
    public var name: String
    public var isLead: Bool
    public var status: String
    public var activity: String
    public var error: String?
    public var model: String
    /// The timestamp of this state on the host. Older hosts omit the field.
    public var at: Int64?

    enum CodingKeys: String, CodingKey { case id, name, lead, status, activity, error, model, at }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = c.value(.id, "")
        name = c.value(.name, "")
        isLead = c.value(.lead, false)
        status = c.value(.status, "offline")
        activity = c.value(.activity, "")
        error = c.value(.error, nil as String?)
        model = c.value(.model, "")
        at = c.value(.at, nil as Int64?)
    }
}

public struct TaskItem: Decodable, Equatable, Sendable {
    public var number: Int
    public var title: String
    public var status: String
    public var who: String?

    enum CodingKeys: String, CodingKey { case n, title, status, who }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        number = c.value(.n, 0)
        title = c.value(.title, "")
        status = c.value(.status, "")
        who = c.value(.who, nil as String?)
    }
}

public struct LogItem: Decodable, Equatable, Sendable {
    public var member: String
    public var kind: String
    public var text: String
    public var at: Int64

    enum CodingKeys: String, CodingKey { case member, kind, text, at }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        member = c.value(.member, "")
        kind = c.value(.kind, "")
        text = c.value(.text, "")
        at = c.value(.at, 0)
    }
}

public struct NamedRoadmap: Decodable, Equatable, Sendable {
    public struct Step: Decodable, Equatable, Sendable {
        public let id: String?
        public let team, title, status: String
        /// The linked project is gone, so `team` is a placeholder. Older hosts omit the field.
        public let teamMissing: Bool?
        public let testedRevision: String?
        public let running: Bool?
        public let number: Int
        public let owner: String?
    }
    public struct Stage: Decodable, Equatable, Sendable {
        public let title, acceptance: String
        public let done: Int
        public let tasks: [Step]
    }
    public let title: String
    public let done, total: Int
    public let milestones: [Stage]
}

public struct GoalProgress: Decodable, Equatable, Sendable {
    public let total, done, working, planned, review: Int
    public let percent: Int?
}

/// `GET /api/team?id=…`: one team's chat and pending approvals.
public struct TeamDetail: Decodable, Equatable, Sendable {
    public var roadmap: NamedRoadmap?
    public var roadmapError: Bool
    public var goal: GoalProgress?
    public var id: String
    public var name: String
    public var launched: Bool
    public var status: String
    public var headline: String
    public var members: [MemberInfo]
    public var messages: [ChatLine]
    public var tasks: [TaskItem]
    public var logs: [LogItem]
    public var perms: [Permission]
    /// Includes the latest steps.
    public var live: LiveActivity?

    enum CodingKeys: String, CodingKey { case id, name, launched, status, headline, members, messages, tasks, logs, perms, goal, roadmap, roadmapError, live }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = c.value(.id, "")
        name = c.value(.name, "")
        launched = c.value(.launched, false)
        status = c.value(.status, "offline")
        headline = c.value(.headline, "")
        members = c.value(.members, [])
        messages = c.value(.messages, [])
        roadmap = c.value(.roadmap, nil as NamedRoadmap?)
        roadmapError = c.value(.roadmapError, false)
        goal = c.value(.goal, nil as GoalProgress?)
        tasks = c.value(.tasks, [])
        logs = c.value(.logs, [])
        perms = c.value(.perms, [])
        live = c.value(.live, nil as LiveActivity?)
    }
}

/// `{"ok": true, "message": "…"}` from the POST actions.
public struct ActionReply: Decodable, Equatable, Sendable {
    public var ok: Bool
    public var message: String
    /// The persisted owner row for a keyed send on supported Windows hosts.
    public var messageID: String?

    enum CodingKeys: String, CodingKey { case ok, message, messageID = "messageId" }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        ok = c.value(.ok, false)
        message = c.value(.message, "")
        messageID = c.value(.messageID, nil as String?)
    }
}

/// `{"text": "…"}` from the voice endpoint.
public struct VoiceReply: Decodable, Equatable, Sendable {
    public var text: String

    enum CodingKeys: String, CodingKey { case text }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        text = c.value(.text, "")
    }
}
