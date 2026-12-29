import Foundation

/// Read-only projection of the same host messages that the live chat can display.
public struct ChatMemoryMap: Sendable {
    public struct SourceID: Hashable, Sendable {
        public let chat: ChatID
        public let team: String
        public let messageID: String
    }

    public struct Node: Identifiable, Equatable, Sendable {
        public let id: SourceID
        public let number: Int
        public let notes: [SavedNote]
    }

    public struct Page: Sendable {
        public let nodes: [Node]
        public let selected: Node?
        public let newer: SourceID?
        public let older: SourceID?
    }

    private let sources: [Node]
    public var hasMemories: Bool { sources.contains { !$0.notes.isEmpty } }

    public init?(state: AppState) {
        guard state.connection == .online, state.failures == 0, let chat = state.openChat,
              let snapshot = state.snapshot, let teamID = state.teamID(for: chat),
              let team = snapshot.team(teamID), team.isJarvis == (chat == .jarvis),
              snapshot.archived?.contains(teamID) != true else { return nil }
        let direct = chat == .jarvis || team.isThread
        var seen = Set<String>()
        let messages = Present.visibleMessages(for: chat, state: snapshot, detail: state.detail)
            .reversed().filter { message in
                guard let id = message.id, !id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
                return seen.insert(id).inserted
            }
        guard !messages.isEmpty else { return nil }
        sources = messages.enumerated().compactMap { index, message in
            guard let id = message.id else { return nil }
            let source = SourceID(chat: chat, team: teamID, messageID: id)
            // Only Windows sees the unshortened original and can vouch for a note's source.
            var noteIDs = Set<String>()
            let notes = message.saved.filter { note in
                direct && message.isFromOwner && message.to == "Anton"
                    && note.mapSource == true && !note.removed
                    && !note.id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    && !note.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    && noteIDs.insert(note.id).inserted
            }
            return Node(id: source, number: messages.count - index, notes: notes)
        }
    }

    public func page(selected: SourceID? = nil, query: String = "", onlyMemories: Bool = false) -> Page {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let filtered: [Node] = sources.compactMap { node in
            let notes = node.notes.filter { term.isEmpty || $0.text.localizedCaseInsensitiveContains(term) }
            guard !notes.isEmpty || (term.isEmpty && !onlyMemories) else { return nil }
            return Node(id: node.id, number: node.number, notes: notes)
        }
        guard !filtered.isEmpty else { return Page(nodes: [], selected: nil, newer: nil, older: nil) }
        let index = filtered.firstIndex { $0.id == selected } ?? 0
        let pageSize = 6
        let start = index - index % pageSize
        let end = min(start + pageSize, filtered.count)
        return Page(nodes: Array(filtered[start..<end]), selected: filtered[index],
                    newer: start > 0 ? filtered[start - pageSize].id : nil,
                    older: end < filtered.count ? filtered[end].id : nil)
    }
}
