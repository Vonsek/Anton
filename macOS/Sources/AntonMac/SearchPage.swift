import Foundation
import JarvisKit

struct ConversationMatch: Identifiable, Equatable {
    // Even identical results reissued by a different search must not reuse
    // an open button from the previous pairing.
    let id = UUID()
    let chat: ChatID
    let hostTeam: String
    let boundary: String
    let preview: String
    let title: String
    let at: Int64
}

struct SearchPage: Decodable, Sendable {
    private struct Hit: Decodable, Sendable {
        let id: String
        let team: String
        let text: String
        let at: Int64
    }

    private let hits: [Hit]

    func matches(in state: JarvisState) -> [ConversationMatch] {
        var seen = [ChatID: Set<String>]()
        return hits.prefix(20).compactMap { hit in
            guard !hit.id.isEmpty, !hit.team.isEmpty else { return nil }
            let target: ChatID
            let display: String
            let hostTeam: String
            if hit.team == "jarvis" {
                guard let host = state.jarvisTeam, !host.isEmpty else { return nil }
                hostTeam = host
                target = .jarvis
                display = "Anton"
            } else {
                guard let project = state.team(hit.team), !project.isJarvis,
                      project.id != state.jarvisTeam else { return nil }
                hostTeam = project.id
                target = .team(project.id)
                display = project.name
            }
            guard seen[target, default: []].insert(hit.id).inserted else { return nil }
            return ConversationMatch(chat: target, hostTeam: hostTeam, boundary: hit.id, preview: hit.text,
                                     title: display, at: hit.at)
        }
    }
}
