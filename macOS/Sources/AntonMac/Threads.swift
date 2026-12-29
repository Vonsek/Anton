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
        guard let team = summary, team.hasLiveWork else { return nil }
        if let activity = team.live {
            let now = state?.now ?? 0
            let quiet = activity.quiet(at: now).map { self("Nothing new for {time}").replacingOccurrences(of: "{time}", with: $0) }
            return join([sentence(activity, anton: withAnton(chat, state)), activity.elapsed(at: now), quiet])
        }
        if team.isThinking || (team.isThread && team.working > 0) {
            return thinking(anton: withAnton(chat, state), activity: team.activity)
        }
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
        if let live = row.live {
            return row.isJarvis || row.isThread ? phrase(live.key, live.object, or: live.short) : sentence(live, anton: false)
        }
        if row.busy { return thinking(anton: row.isJarvis || row.isThread, activity: row.activity) }
        guard let last = row.last else {
            if row.isJarvis { return self("Your personal assistant") }
            return row.isThread || row.status != "off" ? self("Ready") : self("Stopped")
        }
        guard last.isFromOwner else { return Present.oneLine(last.text) }
        return self("You") + " · " + MessageContent.preview(last.text)
    }

    func step(_ step: LiveStep) -> String { phrase(step.key, step.object, or: step.text) }

    /// The host's own text covers steps that are newer than this app.
    private func phrase(_ key: String, _ object: String?, or text: String) -> String {
        guard knows(key), object != nil || !key.contains("{object}") else { return text }
        return self(key).replacingOccurrences(of: "{object}", with: object ?? "")
    }

    /// Who does what, as one sentence.
    private func sentence(_ live: LiveActivity, anton: Bool) -> String {
        let unnamed = live.member.isEmpty || live.member.lowercased() == "lead"
        let name = anton ? "Anton" : unnamed ? self("Lead") : live.member
        let template: String
        var doing = ""
        switch live.kind {
        case "thinking": template = self("{name} is thinking…")
        case "starting": template = self("{name} is starting…")
        default:
            guard knows(live.key), live.object != nil || !live.key.contains("{object}") else { return live.text }
            template = self("{name} is {step}")
            // Only the phrase starts in lower case, never the file name in it.
            let words = self(live.key)
            doing = (words.prefix(1).lowercased() + words.dropFirst()).replacingOccurrences(of: "{object}", with: live.object ?? "")
        }
        // A name or file can hold braces, so neither is searched for slots.
        return template.components(separatedBy: "{name}")
            .map { $0.replacingOccurrences(of: "{step}", with: doing) }.joined(separator: name)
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

extension View {
    /// Links to other conversations open in the app and web pages in the browser. Nothing else opens.
    func opensChats(_ model: Workspace, from line: String?) -> some View {
        environment(\.openURL, OpenURLAction { url in
            guard let link = ChatLink(url) else {
                return ChatLink.isWebPage(url) ? .systemAction : .discarded
            }
            Task { await model.follow(link, from: line) }
            return .handled
        })
    }
}

/// Archives a thread, and asks first when that would lose something.
@MainActor
struct Archiving {
    let model: Workspace
    @Binding var question: String?

    func callAsFunction(_ id: String, asking: Bool = false) {
        if asking || model.archivingLosesSomething(id) { question = id } else { Task { await model.archiveThread(id) } }
    }
}

struct ArchiveQuestion: ViewModifier {
    let model: Workspace
    @Binding var question: String?
    /// Runs once the thread is gone, after the owner has agreed to lose what was not sent.
    var archived: @MainActor (String) -> Void = { _ in }
    @Environment(\.words) private var words

    func body(content: Content) -> some View {
        content.confirmationDialog(
            words("Archive this thread?"),
            isPresented: Binding(get: { question != nil }, set: { if !$0 { question = nil } }),
            titleVisibility: .visible, presenting: question
        ) { id in
            Button(words("Archive"), role: .destructive) {
                Task {
                    await model.archiveThread(id)
                    if let snapshot = model.state.snapshot, snapshot.team(id) == nil { archived(id) }
                }
            }
            Button(words("Cancel"), role: .cancel) {}
        } message: { _ in
            Text(words("Work in progress stops, and what you have not sent is removed."))
        }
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

/// A missed status leaves the team reachable, but its displayed activity can be stale.
struct StopWorkButton: View {
    @ObservedObject var model: Workspace
    let shown: StopTarget
    @State private var question: StopTarget?
    @Environment(\.words) private var words

    var body: some View {
        Button(words("Stop")) {
            if shown.requiresConfirmation { question = shown }
            else { Task { await model.stopWork(shown) } }
        }
        .disabled(!model.online || model.working)
        .onChange(of: shown) { _, _ in question = nil }
        .confirmationDialog(
            words("Status") + " · " + words("Unavailable"),
            isPresented: Binding(get: { question != nil }, set: { if !$0 { question = nil } }),
            titleVisibility: .visible, presenting: question
        ) { target in
            Button(words("Stop") + " · " + words("All agents"), role: .destructive) {
                Task { await model.stopWork(target, confirmed: true) }
            }
            Button(words("Cancel"), role: .cancel) {}
        } message: { _ in
            Text(verbatim: words.title(model.chat, in: model.state.snapshot))
        }
    }
}

/// The live line. A tap lists the steps behind it when the host sends them.
struct LiveLine: View {
    @ObservedObject var model: Workspace
    @Environment(\.words) private var words
    let text: String
    @State private var open = false

    private var count: Int { model.activity?.steps ?? 0 }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if count > 0 {
                Button { open.toggle() } label: {
                    HStack(spacing: 6) {
                        Text(verbatim: text).lineLimit(2).multilineTextAlignment(.leading)
                        Image(systemName: open ? "chevron.up" : "chevron.down").font(.caption).accessibilityHidden(true)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint(words(open ? "Hide steps" : "Show steps"))
            } else {
                Text(verbatim: text).lineLimit(2)
            }
            if open && count > 0 {
                let steps = model.steps
                if steps.count > 5 {
                    ScrollView { list(steps) }.frame(height: 140).defaultScrollAnchor(.bottom)
                } else {
                    list(steps)
                }
            }
        }
        .foregroundStyle(.secondary)
        .task(id: open ? model.state.snapshot?.now : nil) {
            if open { await model.loadSteps() }
        }
        .onChange(of: model.chat) { _, _ in open = false }
    }

    private func list(_ steps: [LiveStep]) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if !steps.isEmpty && count > steps.count {
                Text(verbatim: words("{count} more").replacingOccurrences(of: "{count}", with: "\(count - steps.count)"))
            }
            ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    Text(Date(timeIntervalSince1970: Double(step.at) / 1000), style: .time).monospacedDigit()
                    Text(verbatim: words.step(step)).lineLimit(1).truncationMode(.middle)
                }
                .accessibilityElement(children: .combine)
            }
        }
        .font(.caption)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
