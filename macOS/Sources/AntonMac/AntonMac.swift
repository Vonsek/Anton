import SwiftUI
import JarvisKit

@main
struct AntonMac: App {
    @NSApplicationDelegateAdaptor(Background.self) private var background
    @StateObject private var model = Background.model
    @AppStorage("language") private var language = "en"
    private var words: Words { Words(language) }

    init() { Background.prepare() }

    var body: some Scene {
        Window("Anton", id: "anton") {
            Desktop(model: model)
                .environment(\.words, words)
                .environment(\.layoutDirection, words.choice.rtl ? .rightToLeft : .leftToRight)
                .environment(\.locale, Locale(identifier: words.choice.id))
        }
        .defaultSize(width: 1120, height: 760)
        .windowStyle(.hiddenTitleBar)
        .commands { AntonCommands(model: model, words: words) }
    }
}

struct AntonCommands: Commands {
    @ObservedObject var model: Workspace
    let words: Words
    @Environment(\.openWindow) private var openWindow

    var body: some Commands {
        // The menus exist without a window, so the Dock and a notification can open it.
        let _ = Background.onShow { openWindow(id: "anton") }
        let menu = model.threadMenu
        CommandGroup(replacing: .newItem) {
            Button(words("New thread")) { Task { await model.newThread(from: menu) } }
                .keyboardShortcut("n")
                .disabled(!model.supportsThreads || !model.online || model.working)
            Button(words("Open the main conversation")) { Task { await model.open(.jarvis) } }
                .keyboardShortcut("1")
                .disabled(!model.paired)
            Button(words("Refresh")) { Task { await model.refresh() } }
                .keyboardShortcut("r")
                .disabled(!model.paired)
        }
    }
}

struct NotificationSetting: View {
    @ObservedObject var attention: Attention
    @Environment(\.words) private var words
    @AppStorage(Attention.setting) private var on = true

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Toggle(words("Notifications"), isOn: $on)
                .onChange(of: on, initial: true) { _, on in if on { attention.ask() } }
            if on && attention.denied {
                Text(words("Allow notifications for Anton in System Settings")).font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

struct Desktop: View {
    @ObservedObject var model: Workspace

    init(model: Workspace) {
        _ = Typography.prepare
        self.model = model
    }

    @Environment(\.colorScheme) var scheme
    @Environment(\.words) var words
    @Environment(\.accessibilityReduceMotion) var reduced
    @State private var inspector = false
    @State private var confirm = false
    @State private var settings = false
    @State private var connecting = false
    @State private var showSearch = false
    @State private var archiving: String?
    private var archive: Archiving { Archiving(model: model, question: $archiving) }
    private var palette: Palette { Palette(dark: scheme == .dark) }

    var body: some View {
        Group {
            if model.paired {
                HStack(spacing: 0) {
                    sidebar
                    Divider()
                    VStack(spacing: 0) {
                        header
                        problem
                        Conversation(model: model)
                    }
                    if inspector && model.chat != .jarvis && !model.inThread {
                        Divider()
                        ProjectPanel(model: model).frame(width: 275)
                            .transition(.move(edge: .trailing).combined(with: .opacity))
                    }
                }
            } else {
                VStack(spacing: 0) {
                    PairWindow(model: model)
                    problem.padding(.bottom, 28)
                }
            }
        }
        .frame(minWidth: 890, minHeight: 610)
        .background(palette.surface.ignoresSafeArea())
        .tint(palette.copper)
        .animation(reduced ? nil : .smooth(duration: 0.34), value: model.paired)
        .animation(reduced ? nil : .smooth(duration: 0.3), value: inspector)
        .onChange(of: model.paired) { _, connected in
            if !connected { showSearch = false }
        }
        .modifier(ArchiveQuestion(model: model, question: $archiving))
        .sheet(isPresented: $showSearch, onDismiss: {
            model.searchQuery = ""
            model.closeSearch()
        }) {
            ConversationSearchView(model: model, presented: $showSearch, query: $model.searchQuery)
        }
        // A new link for the same computer keeps the drafts.
        .sheet(isPresented: $connecting) {
            VStack(spacing: 0) {
                HStack {
                    Spacer()
                    Button(words("Close")) { connecting = false }.keyboardShortcut(.cancelAction)
                }.padding([.top, .horizontal], 20)
                PairWindow(model: model)
                if let message = model.alert { Text(words(message)).padding(.bottom, 24) }
            }
            .frame(width: 640, height: 560)
        }
        .onChange(of: model.refusal) { _, refusal in
            if refusal == nil { connecting = false }
        }
        .sheet(isPresented: $settings) {
            VStack(alignment: .leading, spacing: 22) {
                HStack {
                    Text(words("Settings")).font(.title2.bold())
                    Spacer()
                    Button(words("Close")) { settings = false }.keyboardShortcut(.cancelAction)
                }
                LanguagePicker()
                NotificationSetting(attention: Background.attention)
                Divider()
                Label(model.host, systemImage: "desktopcomputer").textSelection(.enabled)
                ResourceSettingsView(model: model)
                Button(words("Disconnect"), role: .destructive) { confirm = true }
                    .confirmationDialog(words("Disconnect this Mac?"), isPresented: $confirm, titleVisibility: .visible) {
                        Button(words("Disconnect"), role: .destructive) {
                            settings = false
                            model.disconnect()
                        }
                        Button(words("Cancel"), role: .cancel) {}
                    } message: { Text(words("This removes the saved link and drafts on this Mac. Your messages stay on Windows.")) }
            }
            .padding(28).frame(width: 420)
        }
    }

    private var sidebar: some View {
        let attention = model.chatsNeedingAttention
        let projects = model.state.rows.filter { !$0.isJarvis && !$0.isThread }
        return VStack(alignment: .leading, spacing: 18) {
            HStack(spacing: 9) {
                Horizon(phase: model.state.snapshot?.jarvisSummary?.phase).frame(width: 52, height: 42)
                Text("Anton").font(.system(size: 24, weight: .semibold)).tracking(-0.9)
            }.padding(.top, 21).padding(.leading, 3)
            Button { showSearch = true } label: {
                Label(words("Search conversations"), systemImage: "magnifyingglass")
                    .lineLimit(2).multilineTextAlignment(.leading)
                    .padding(.horizontal, 12).padding(.vertical, 10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.raised, in: .rect(cornerRadius: 10))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain).keyboardShortcut("k", modifiers: .command)
            .help(words("Search conversations") + " (⌘K)")
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 4) {
                    chatButton(.jarvis, name: "Anton", busy: model.state.snapshot?.jarvisSummary?.leadBusy ?? false,
                               unread: model.state.snapshot?.jarvisSummary?.unread ?? 0, needsAttention: attention.contains(.jarvis))
                    if model.supportsThreads { threadList(attention) }
                    Text(words("Projects")).font(.subheadline.weight(.medium)).foregroundStyle(.secondary)
                        .padding(.leading, 12).padding(.top, 20).padding(.bottom, 6)
                    ForEach(projects) { row in
                        chatButton(row.id, name: row.name, busy: row.busy, unread: row.unread,
                                   needsAttention: attention.contains(row.id))
                    }
                    if projects.isEmpty {
                        Text(words("Projects will appear here when you start working with Anton."))
                            .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            .padding(.horizontal, 12)
                    }
                }
            }
            Button { settings = true } label: {
                Label(words("Settings"), systemImage: "gearshape").padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }
            .buttonStyle(.plain).keyboardShortcut(",")
        }
        .padding(.horizontal, 12).padding(.bottom, 10).frame(width: 240)
        .background(palette.rail.ignoresSafeArea())
    }

    @ViewBuilder private func threadList(_ attention: Set<ChatID>) -> some View {
        let menu = model.threadMenu
        HStack {
            Text(words("Threads")).font(.subheadline.weight(.medium)).foregroundStyle(.secondary)
            Spacer(minLength: 0)
            Group {
                if let projects = model.state.snapshot?.projects, !projects.isEmpty {
                    Menu {
                        NewThreadChoices(projects: projects) { project in
                            Task { await model.newThread(in: project, from: menu) }
                        }
                    } label: {
                        Image(systemName: "plus").frame(width: 24, height: 24).contentShape(Rectangle())
                    }
                    .menuStyle(.button).menuIndicator(.hidden).fixedSize()
                } else {
                    Button { Task { await model.newThread(from: menu) } } label: {
                        Image(systemName: "plus").frame(width: 24, height: 24).contentShape(Rectangle())
                    }
                }
            }
            .buttonStyle(.plain).disabled(!model.online || model.working)
            .help(words("New thread") + " (⌘N)").accessibilityLabel(words("New thread"))
        }
        .padding(.horizontal, 12).padding(.top, 20).padding(.bottom, 2)
        ForEach(model.state.threadGroups) { group in
            if let project = group.project {
                Label { Text(verbatim: project).lineLimit(1) } icon: { Image(systemName: "folder") }
                    .font(.subheadline.weight(.medium)).foregroundStyle(.secondary)
                    .padding(.horizontal, 12).padding(.top, 14).padding(.bottom, 2)
                    .accessibilityAddTraits(.isHeader)
            }
            threadRows(group, attention)
        }
    }

    private func threadRows(_ group: ThreadGroup, _ attention: Set<ChatID>) -> some View {
        ForEach(group.rows) { row in
            chatButton(row.id, name: words.title(row), busy: row.busy, unread: row.unread,
                       needsAttention: attention.contains(row.id))
                .help(words.status(row.id, in: model.state.current))
                .contextMenu {
                    if let id = row.id.teamID {
                        Button(words("Archive")) { archive(id) }
                            .disabled(!model.online || model.working)
                    }
                }
        }
    }

    private func chatButton(_ id: ChatID, name: String, busy: Bool, unread: Int, needsAttention: Bool) -> some View {
        let active = id == model.chat
        return Button {
            Task { await model.open(id) }
        } label: {
            HStack(spacing: 10) {
                Image(systemName: id == .jarvis || model.state.snapshot?.team(id.teamID ?? "")?.isThread == true ? "bubble.left" : "folder")
                    .frame(width: 17).foregroundStyle(active ? palette.copper : Color.secondary)
                Text(verbatim: name).font(.body.weight(active ? .semibold : .regular)).lineLimit(1)
                Spacer(minLength: 0)
                if unread > 0 { Text("\(unread)").font(.caption.monospacedDigit()).foregroundStyle(palette.copper) }
                if needsAttention {
                    Image(systemName: "exclamationmark.circle.fill").foregroundStyle(palette.copper)
                        .accessibilityLabel(words("Needs your attention")).help(words("Needs your attention"))
                } else if busy {
                    Circle().fill(palette.mint).frame(width: 6, height: 6).accessibilityLabel(words("Working"))
                }
            }
            .padding(.horizontal, 12).frame(height: 39).contentShape(Rectangle())
            .background(active ? palette.copper.opacity(0.13) : Color.clear, in: .rect(cornerRadius: 10))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(active ? .isSelected : [])
    }

    private var header: some View {
        HStack(spacing: 10) {
            if let origin = model.trail.last {
                let name = words.title(origin.chat, in: model.state.snapshot)
                Button { Task { await model.goBack() } } label: {
                    HStack(spacing: 5) {
                        Image(systemName: "chevron.backward")
                        Text(verbatim: name).lineLimit(1).truncationMode(.tail)
                    }
                    .foregroundStyle(palette.copper).padding(.vertical, 5).contentShape(Rectangle())
                }
                .buttonStyle(.plain).keyboardShortcut("[", modifiers: .command)
                .help(words("Back") + " (⌘[)").accessibilityLabel(words("Back") + ", " + name)
                Divider().frame(height: 16)
            }
            Text(verbatim: words.title(model.chat, in: model.state.snapshot)).font(.headline).lineLimit(1)
            Spacer()
            HStack(spacing: 6) {
                Circle().fill(model.online ? palette.mint : palette.copper).frame(width: 7, height: 7)
                Text(model.online ? "Windows · " + words("Online") : words(model.state.connection == .connecting ? "Connecting…" : "Offline"))
                    .font(.callout).foregroundStyle(.secondary).lineLimit(1)
            }.help(model.host)
            if !model.online {
                Button(words("Try again")) { Task { await model.refresh() } }
            }
            MemoryMapButton(model: model)
            if model.inThread, let id = model.chat.teamID {
                Button { archive(id) } label: {
                    Image(systemName: "archivebox").font(.title3).padding(5)
                }
                .buttonStyle(.plain).disabled(!model.online || model.working)
                .help(words("Archive")).accessibilityLabel(words("Archive"))
            } else if model.chat != .jarvis {
                Button { inspector.toggle() } label: {
                    Image(systemName: "sidebar.right").font(.title3).padding(5)
                }
                .buttonStyle(.plain).help(words("Show project details")).accessibilityLabel(words("Show project details"))
            }
        }.padding(.horizontal, 24).frame(height: 55)
    }

    /// Why Windows does not answer, when the reason says more than the status.
    private var offlineReason: String? {
        if let refusal = model.refusal { return refusal }
        guard case .offline(let reason) = model.state.connection, reason != "Offline" else { return nil }
        return reason
    }

    @ViewBuilder private var problem: some View {
        if let message = model.alert {
            HStack(spacing: 12) {
                Image(systemName: "exclamationmark.circle").foregroundStyle(palette.copper)
                Text(words(message)).fixedSize(horizontal: false, vertical: true)
                Button { model.alert = nil } label: { Image(systemName: "xmark") }
                    .buttonStyle(.plain).accessibilityLabel(words("Close"))
            }.padding(12).background(palette.copper.opacity(0.09), in: .rect(cornerRadius: 12))
                .padding(.horizontal, 22)
        } else if let offlineReason {
            HStack(spacing: 12) {
                Label(words(offlineReason), systemImage: "wifi.exclamationmark")
                    .fixedSize(horizontal: false, vertical: true)
                if model.refusal != nil { Button(words("Connect")) { connecting = true } }
            }
            .padding(12).background(palette.copper.opacity(0.09), in: .rect(cornerRadius: 12))
            .padding(.horizontal, 22)
        }
    }
}
