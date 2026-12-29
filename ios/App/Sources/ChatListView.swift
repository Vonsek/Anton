import SwiftUI
import JarvisKit

/// The start page: Anton, what needs the owner, the threads and then the projects.
struct ChatListView: View {
    @Environment(AppModel.self) private var model
    @EnvironmentObject private var desk: Workspace
    @Environment(\.words) private var words
    @Environment(\.verticalSizeClass) private var verticalSize
    @State private var path: [ChatID] = []
    @State private var showSettings = false
    @State private var connecting = false
    @Environment(\.scenePhase) private var phase
    @State private var shared: SharedDraft?
    @State private var drafts: [SharedDraft] = []
    @State private var archiving: String?
    private var archive: Archiving { Archiving(model: desk, question: $archiving) }
    /// The questions have just moved, so a tap could land on another one than the owner read.
    @State private var needsMoved = 0
    @State private var settling = false

    private var needs: [Need] {
        desk.state.urgentNeeds.filter { desk.listedApproval(for: $0) != nil || desk.listedInterruption(for: $0) != nil }
    }

    private func loadShared(open: Bool) {
        guard Extras.sharing else { return }
        do {
            drafts = try SharedDraft.pending()
            if open && !showSettings && shared == nil { shared = drafts.first }
        } catch {
            model.show(words("Could not share this item."), error: true)
        }
    }

    var body: some View {
        NavigationStack(path: $path) {
            content
                .navigationTitle("Anton")
                .navigationBarTitleDisplayMode(.inline)
                .solidBar()
                // At the bottom it would sit on top of the composer.
                .searchable(text: $desk.searchQuery, placement: .navigationBarDrawer(displayMode: .automatic), prompt: Text(words("Search conversations")))
                .task(id: desk.searchQuery) { await desk.searchConversations(desk.searchQuery) }
                .toolbar {
                    if !drafts.isEmpty {
                        ToolbarItem(placement: .topBarTrailing) {
                            Button(words("Shared drafts"), systemImage: "tray.full") { shared = drafts.first }
                        }
                    }
                    ToolbarItem(placement: .principal) {
                        Text(verbatim: "Anton").font(.custom("Manrope-Medium", size: 22, relativeTo: .title2)).bold()
                    }
                    ToolbarItem(placement: .topBarLeading) { ConnectionBadge() }
                    ToolbarItem(placement: .topBarTrailing) {
                        Button(words("Settings"), systemImage: "gearshape") { showSettings = true }
                    }
                }
                .navigationDestination(for: ChatID.self) { chat in
                    ChatView(chat: chat)
                }
                .sheet(isPresented: $showSettings) { SettingsView() }
                // A new link for the same computer keeps the drafts.
                .background { Color.clear.sheet(isPresented: $connecting) { PairingView() } }
        }
        .modifier(ArchiveQuestion(model: desk, question: $archiving, archived: model.discardVoice))
        .sheet(item: $shared, onDismiss: { loadShared(open: false) }) { draft in
            SharedDraftView(draft: draft)
        }
        .onChange(of: phase, initial: true) { _, value in
            if value == .active { loadShared(open: true) }
        }
        .onChange(of: path) { before, now in
            let target = now.last ?? .jarvis
            if now.isEmpty { desk.leaveTrail() }
            let steps = before.count - now.count
            if desk.leadsBack(steps, to: target) {
                Task { await desk.goBack(steps) }
                return
            }
            guard target != desk.chat else { return }
            Task { await desk.open(target) }
        }
        .onChange(of: desk.chat) { _, chat in
            // The model leaves a conversation that was archived or removed.
            guard let shown = path.last, shown != chat else { return }
            // A link opens on top of the chat it was pressed in.
            if desk.trail.last?.chat == shown {
                path.append(chat)
            } else {
                path = chat == .jarvis ? [] : [chat]
            }
        }
        .onChange(of: ShortcutNavigation.shared.route.pending, initial: true) { _, requested in
            guard requested else { return }
            var destination = path
            if ShortcutNavigation.shared.route.consume(into: &destination) {
                showSettings = false
                desk.leaveTrail()
                path = destination
            }
        }
    }

    @ViewBuilder
    private var content: some View {
        if desk.state.snapshot == nil {
            if let problem {
                ContentUnavailableView {
                    Label(words("Offline"), systemImage: "wifi.exclamationmark")
                } description: {
                    Text(words(problem))
                } actions: {
                    Button(words("Try again")) { Task { await desk.refresh() } }
                        .buttonStyle(.borderedProminent)
                    if desk.refusal != nil { Button(words("Connect")) { connecting = true } }
                }
            } else {
                ProgressView(words("Connecting…"))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        } else if desk.searchQuery.trimmingCharacters(in: .whitespaces).isEmpty {
            list
        } else {
            results
        }
    }

    private var problem: String? {
        switch desk.state.connection {
        case .offline(let message), .refused(let message): return message
        default: return nil
        }
    }

    private var greeting: Text {
        let hour = Calendar.current.component(.hour, from: Date())
        let hello = words(hour < 5 || hour >= 18 ? "Good evening" : hour < 10 ? "Good morning" : "Hello")
        let name = desk.state.snapshot?.firstName ?? ""
        return Text(verbatim: name.isEmpty ? "" : "\(hello), ")
            + Text(verbatim: name.isEmpty ? "Anton" : name).font(.custom("InstrumentSerif-Italic", size: 45, relativeTo: .largeTitle))
            + Text(verbatim: ".").foregroundColor(ChatPalette.action)
    }

    private var list: some View {
        List {
            if let assistant = desk.state.rows.first(where: { $0.isJarvis }) { hero(assistant) }
            if let problem {
                VStack(alignment: .leading, spacing: 10) {
                    Label(words(problem), systemImage: "wifi.exclamationmark")
                    HStack {
                        Button(words("Try again")) { Task { await desk.refresh() } }
                        if desk.refusal != nil { Button(words("Connect")) { connecting = true } }
                    }
                    .buttonStyle(.bordered)
                }
                .padding(.vertical, 4)
                .listRowBackground(ChatPalette.surface)
            }
            let questions = desk.ownerQuestions
            if !needs.isEmpty || !questions.isEmpty {
                Section {
                    ForEach(needs) { need in
                        NeedCard(need: need) { path = [$0] }
                            .disabled(settling)
                            .listRowBackground(ChatPalette.surface)
                    }
                    ForEach(questions, id: \.self) { shown in
                        NavigationLink(value: shown.chat) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(verbatim: words.title(shown.chat, in: desk.state.snapshot))
                                    .font(.footnote).foregroundStyle(.secondary)
                                Text(verbatim: shown.ask.question).font(.headline)
                            }
                        }
                        .listRowBackground(ChatPalette.surface)
                    }
                } header: { title("Needs your attention") }
            }
            if desk.supportsThreads {
                let groups = desk.state.threadGroups
                Section {
                    if let loose = groups.first(where: { $0.project == nil }) { threads(loose) }
                } header: {
                    HStack {
                        title("Threads")
                        Spacer()
                        newThreadButton
                            .buttonStyle(.bordered)
                            .disabled(!desk.online || desk.working)
                    }
                    .textCase(nil)
                }
                ForEach(groups.filter { $0.project != nil }) { group in
                    Section { threads(group) } header: {
                        Label { Text(verbatim: group.id).lineLimit(1) } icon: { Image(systemName: "folder") }
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .textCase(nil)
                    }
                }
            }
            let projects = desk.state.rows.filter { !$0.isJarvis && !$0.isThread }
            if !projects.isEmpty {
                Section {
                    ForEach(projects) { row in link(row) }
                } header: { title("Projects") }
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            Composer(chat: .jarvis) { path = [.jarvis] }
        }
        // Plain lists pin their headings on top of the rows, where they cannot be read.
        .listStyle(.grouped)
        .scrollContentBackground(.hidden)
        .background(ChatPalette.paper)
        .refreshable { await desk.refresh() }
        .onChange(of: needs.map(\.id)) { _, _ in
            settling = true
            needsMoved += 1
        }
        .task(id: needsMoved) {
            try? await Task.sleep(for: .milliseconds(500))
            if !Task.isCancelled { settling = false }
        }
    }

    private func threads(_ group: ThreadGroup) -> some View {
        ForEach(group.rows) { row in
            if let id = row.id.teamID {
                link(row)
                    .accessibilityIdentifier("thread.\(group.id).\(id)")
                    .swipeActions(allowsFullSwipe: false) {
                        Button(words("Archive"), systemImage: "archivebox") {
                            archive(id, asking: model.unsentVoice.contains { $0.chat == .team(id) })
                        }
                        .disabled(!desk.online || desk.working)
                    }
            }
        }
    }

    @ViewBuilder
    private var newThreadButton: some View {
        let menu = desk.threadMenu
        if let projects = desk.state.snapshot?.projects, !projects.isEmpty {
            Menu(words("New thread"), systemImage: "plus") {
                NewThreadChoices(projects: projects) { startThread(in: $0, from: menu) }
            }
        } else {
            Button(words("New thread"), systemImage: "plus") { startThread(from: menu) }
        }
    }

    private func startThread(in project: HostProject? = nil, from menu: Workspace.ThreadMenu) {
        let origin = path
        Task {
            guard path == origin else { return }
            // Opening the main conversation changes the path while desk.chat stays .jarvis.
            let opened = await desk.newThread(in: project, from: menu) { path == origin }
            guard let opened, path == origin else { return }
            path = [opened]
        }
    }

    private func title(_ key: String) -> some View {
        Text(words(key))
            .font(.custom("Manrope-Medium", size: 19, relativeTo: .title3)).bold()
            .textCase(nil)
            .foregroundStyle(Color.primary)
    }

    private func link(_ row: ChatRow) -> some View {
        NavigationLink(value: row.id) { ChatRowView(row: row) }
            .listRowBackground(ChatPalette.paper)
    }

    private func hero(_ assistant: ChatRow) -> some View {
        VStack(spacing: 10) {
            if verticalSize != .compact {
                Button {
                    model.toggleRecording(for: .jarvis)
                } label: {
                    Horizon().frame(maxHeight: 210).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(words(model.isRecording ? "Stop and send" : "Talk to Anton"))
                .disabled(model.isTranscribing)
            }
            Button {
                path.append(assistant.id)
            } label: {
                VStack(spacing: 10) {
                    greeting
                        .font(.custom("Manrope-Medium", size: 36, relativeTo: .largeTitle))
                        .tracking(-1.3)
                        .minimumScaleFactor(0.7)
                        .lineLimit(2)
                    Text(verbatim: words.preview(assistant))
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                    HStack {
                        Text(words("Open the main conversation"))
                        if assistant.unread > 0 {
                            Text(verbatim: "(\(assistant.unread))").accessibilityLabel(words("Unread") + " \(assistant.unread)")
                        }
                        Image(systemName: "arrow.forward").accessibilityHidden(true)
                    }
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(ChatPalette.action)
                }
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
                // A plain button ignores touches between its lines of text.
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
        .frame(maxWidth: .infinity)
        .padding(.bottom, 14)
        .listRowSeparator(.hidden)
        .listRowBackground(ChatPalette.paper)
    }

    private var results: some View {
        List {
            if let issue = desk.searchIssue {
                Label(words(issue), systemImage: "exclamationmark.circle")
            } else if desk.searching {
                ProgressView(words("Searching"))
            } else if desk.searchHits.isEmpty {
                Text(words("No matches")).foregroundStyle(.secondary)
            }
            ForEach(desk.searchHits) { hit in
                Button { openHit(hit) } label: {
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(alignment: .firstTextBaseline) {
                            Text(verbatim: words.title(hit.chat, in: desk.state.snapshot)).font(.headline).lineLimit(1)
                            Spacer(minLength: 8)
                            Ago(at: hit.at).font(.caption).foregroundStyle(.secondary)
                        }
                        Text(verbatim: MessageContent.preview(hit.preview))
                            .font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(desk.searching || desk.working || !desk.online)
                .listRowBackground(ChatPalette.paper)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(ChatPalette.paper)
    }

    private func openHit(_ hit: ConversationMatch) {
        Task {
            guard await desk.openSearchHit(hit) else { return }
            desk.searchQuery = ""
            path = [hit.chat]
        }
    }
}

extension View {
    /// Rows that scroll under a clear bar make its title hard to read.
    func solidBar() -> some View {
        toolbarBackground(ChatPalette.paper, for: .navigationBar).toolbarBackground(.visible, for: .navigationBar)
    }
}

struct ConnectionBadge: View {
    @EnvironmentObject private var desk: Workspace
    @Environment(\.words) private var words

    private var look: (Color, String) {
        switch desk.state.connection {
        case .online: return (.green, "Online")
        case .connecting: return (.gray, "Connecting…")
        case .offline: return (.red, "Offline")
        case .refused: return (.orange, "Offline")
        }
    }

    var body: some View {
        HStack(spacing: 6) {
            Circle().fill(look.0).frame(width: 8, height: 8).accessibilityHidden(true)
            Text(words(look.1)).font(.footnote).foregroundStyle(.secondary).fixedSize()
        }
        .accessibilityElement(children: .combine)
    }
}

struct ChatRowView: View {
    @Environment(\.words) private var words
    let row: ChatRow
    @ScaledMetric(relativeTo: .body) private var avatarSize: CGFloat = 46

    var body: some View {
        HStack(spacing: 12) {
            Avatar(name: words.title(row), isJarvis: row.isJarvis, status: row.status, busy: row.busy, size: avatarSize)
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline) {
                    Text(verbatim: words.title(row)).font(.headline).lineLimit(1)
                    Spacer(minLength: 8)
                    if let last = row.last {
                        Ago(at: last.at).font(.caption).foregroundStyle(.secondary)
                    }
                }
                HStack(alignment: .firstTextBaseline) {
                    Text(verbatim: words.preview(row))
                        .font(.subheadline)
                        .foregroundStyle(row.busy ? ChatPalette.action : .secondary)
                        .lineLimit(2)
                    Spacer(minLength: 8)
                    if row.unread > 0 {
                        Text(verbatim: "\(row.unread)")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(ChatPalette.onAction)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(ChatPalette.action, in: Capsule())
                            .accessibilityLabel(words("Unread") + " \(row.unread)")
                    }
                }
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        // The coloured dot says the same thing without words.
        .accessibilityValue(words.status(row.status))
    }
}

struct Avatar: View {
    let name: String
    let isJarvis: Bool
    let status: String?
    let busy: Bool
    let size: CGFloat

    var body: some View {
        ZStack(alignment: .bottomTrailing) {
            RoundedRectangle(cornerRadius: size * 0.3, style: .continuous)
                .fill(isJarvis ? ChatPalette.action.opacity(0.18) : Color(.tertiarySystemFill))
                .frame(width: size, height: size)
                .overlay {
                    Text(isJarvis ? "A" : Present.initials(name))
                        .font(.system(size: size * 0.36, weight: .semibold, design: .rounded))
                        .foregroundStyle(isJarvis ? ChatPalette.action : .primary)
                }
                .overlay {
                    if busy {
                        RoundedRectangle(cornerRadius: size * 0.3, style: .continuous).stroke(ChatPalette.action.opacity(0.6), lineWidth: 2)
                    }
                }
            if let status {
                Circle()
                    .fill(StatusColor.of(status))
                    .frame(width: size * 0.26, height: size * 0.26)
                    .overlay(Circle().stroke(Color(.secondarySystemGroupedBackground), lineWidth: 2))
            }
        }
        .accessibilityHidden(true)
    }
}

enum StatusColor {
    static func of(_ status: String) -> Color {
        switch status {
        case "working": return .blue
        case "waiting": return .orange
        case "error": return .red
        case "idle": return .green
        case "paused": return .purple
        default: return .gray
        }
    }
}
