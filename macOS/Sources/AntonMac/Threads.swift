import Foundation
import JarvisKit
import SwiftUI

/// Names, previews and live status shared by the Mac and iPhone. Host
/// placeholders are translated for display and never sent back to Windows.
extension Words {
    func title(_ chat: ChatID, in state: JarvisState?) -> String {
        guard let id = chat.teamID else { return "Anton" }
        guard let team = state?.team(id) else { return "" }
        return team.isUntitledThread ? self("New thread") : team.name
    }

    func title(_ row: ChatRow) -> String {
        row.isThread && row.name == untitledThread ? self("New thread") : row.name
    }

    func sender(_ line: ThreadLine, in chat: ChatID, state: JarvisState?) -> String {
        if line.isMine { return self("You") }
        switch line.sender {
        case briefSender: return self("Main chat")
        case "discord": return "Discord"
        case "Lead": return withAnton(chat, state) ? "Anton" : self("Lead")
        default: return line.sender
        }
    }

    /// What is happening right now, or nil when the conversation is at rest.
    func live(_ chat: ChatID, in state: JarvisState?) -> String? {
        let summary = chat == .jarvis ? state?.jarvisSummary : state?.team(chat.teamID ?? "")
        guard let team = summary else { return nil }
        if team.isThinking || (team.isThread && team.working > 0) {
            return thinking(anton: withAnton(chat, state), activity: team.activity)
        }
        guard team.working > 0 else { return nil }
        return join([self("Working") + " · \(team.working)/\(team.members)", team.activity])
    }

    /// The line under a conversation's title.
    func status(_ chat: ChatID, in state: JarvisState?) -> String {
        if let current = live(chat, in: state) { return current }
        guard let id = chat.teamID else { return self("Your personal assistant") }
        guard let team = state?.team(id) else { return "" }
        if !team.launched && !team.isThread { return self("Stopped") }
        if team.launched && ["waiting", "error", "paused"].contains(team.status) { return status(team.status) }
        return team.project ?? self("Ready")
    }

    func preview(_ row: ChatRow) -> String {
        if row.busy { return thinking(anton: row.isJarvis || row.isThread, activity: row.activity) }
        guard let last = row.last else {
            if row.isJarvis { return self("Your personal assistant") }
            return row.isThread || row.status != "off" ? self("Ready") : self("Stopped")
        }
        guard last.isFromOwner else { return Present.oneLine(last.text) }
        return self("You") + " · " + MessageContent.preview(last.text)
    }

    private func thinking(anton: Bool, activity: String?) -> String {
        join([self("{name} is thinking…").replacingOccurrences(of: "{name}", with: anton ? "Anton" : self("Lead")), activity])
    }

    private func withAnton(_ chat: ChatID, _ state: JarvisState?) -> Bool {
        guard let id = chat.teamID else { return true }
        return state?.team(id)?.isThread == true
    }

    private func join(_ parts: [String?]) -> String {
        parts.compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
    }
}

/// A new thread works on its own or in a folder that the host already knows.
struct NewThreadChoices: View {
    @Environment(\.words) private var words
    let projects: [HostProject]
    let start: (HostProject?) -> Void

    var body: some View {
        Button(words("New thread"), systemImage: "plus") { start(nil) }
        Section(words("New thread in a project folder")) {
            ForEach(projects) { project in
                Button { start(project) } label: {
                    Text(verbatim: project.name)
                    Text(verbatim: project.path)
                    Image(systemName: "folder")
                }
            }
        }
    }
}
