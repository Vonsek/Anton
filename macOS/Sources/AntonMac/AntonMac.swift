import SwiftUI
import JarvisKit

@main
struct AntonMac: App {
    @StateObject private var model = Workspace(vault: MacKeychain(), transport: WindowsHost())
    @AppStorage("language") private var language = "en"
    @Environment(\.scenePhase) private var phase
    private var words: Words { Words(language) }

    var body: some Scene {
        Window("Anton", id: "anton") {
            Desktop(model: model)
                .environment(\.words, words)
                .environment(\.layoutDirection, words.choice.rtl ? .rightToLeft : .leftToRight)
                .environment(\.locale, Locale(identifier: words.choice.id))
                .task { await model.restore() }
                .task(id: phase) {
                    while !Task.isCancelled {
                        if phase == .active { await model.refresh() }
                        let delay = phase == .active ? min(15, 2 + model.state.failures * 2) : 10
                        do { try await Task.sleep(for: .seconds(delay)) }
                        catch { return }
                    }
                }
        }
        .defaultSize(width: 1120, height: 760)
        .windowStyle(.hiddenTitleBar)
        .commands {
            CommandGroup(replacing: .newItem) {
                Button(words("Open the main conversation")) { Task { await model.open(.jarvis) } }
                    .keyboardShortcut("1")
                    .disabled(!model.paired)
                Button(words("Refresh")) { Task { await model.refresh() } }
                    .keyboardShortcut("r")
                    .disabled(!model.paired)
            }
        }
    }
}

struct Palette {
    let dark: Bool
    var surface: Color { dark ? Color(red: 0.036, green: 0.043, blue: 0.066) : Color(red: 0.982, green: 0.979, blue: 0.968) }
    var rail: Color { dark ? Color(red: 0.062, green: 0.070, blue: 0.098) : Color(red: 0.945, green: 0.944, blue: 0.931) }
    var copper: Color { dark ? Color(red: 1, green: 0.676, blue: 0.490) : Color(red: 0.65, green: 0.264, blue: 0.094) }
    var mint: Color { dark ? Color(red: 0.454, green: 0.816, blue: 0.700) : Color(red: 0.083, green: 0.435, blue: 0.334) }
    var raised: Color { dark ? Color.white.opacity(0.055) : .white }
    var line: Color { Color.primary.opacity(0.09) }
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
    @State private var showSearch = false
    @State private var searchTerm = ""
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
                    if inspector && model.chat != .jarvis {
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
            if !connected { showSearch = false; searchTerm = "" }
        }
        .sheet(isPresented: $showSearch, onDismiss: {
            searchTerm = ""
            model.closeSearch()
        }) {
            ConversationSearchView(model: model, presented: $showSearch, query: $searchTerm)
        }
        .sheet(isPresented: $settings) {
            VStack(alignment: .leading, spacing: 22) {
                HStack {
                    Text(words("Settings")).font(.title2.bold())
                    Spacer()
                    Button(words("Close")) { settings = false }.keyboardShortcut(.cancelAction)
                }
                LanguagePicker()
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
                    Text(words("Projects")).font(.subheadline.weight(.medium)).foregroundStyle(.secondary)
                        .padding(.leading, 12).padding(.top, 20).padding(.bottom, 6)
                    ForEach(model.state.rows.filter { !$0.isJarvis }) { row in
                        chatButton(row.id, name: row.name, busy: row.busy, unread: row.unread,
                                   needsAttention: attention.contains(row.id))
                    }
                    if model.state.rows.count <= 1 {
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
        .padding(.horizontal, 12).padding(.bottom, 10).frame(width: 214)
        .background(palette.rail.ignoresSafeArea())
    }

    private func chatButton(_ id: ChatID, name: String, busy: Bool, unread: Int, needsAttention: Bool) -> some View {
        let active = id == model.chat
        return Button {
            Task { await model.open(id) }
        } label: {
            HStack(spacing: 10) {
                Image(systemName: id == .jarvis ? "bubble.left" : "folder")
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
            Text(verbatim: model.title).font(.headline).lineLimit(1)
            Spacer()
            HStack(spacing: 6) {
                Circle().fill(model.online ? palette.mint : palette.copper).frame(width: 7, height: 7)
                Text(model.online ? "Windows · " + words("Online") : words(model.state.connection == .connecting ? "Connecting…" : "Offline"))
                    .font(.callout).foregroundStyle(.secondary).lineLimit(1)
            }.help(model.host)
            if !model.online {
                Button(words("Try again")) { Task { await model.refresh() } }
            }
            if model.chat != .jarvis {
                Button { inspector.toggle() } label: {
                    Image(systemName: "sidebar.right").font(.title3).padding(5)
                }
                .buttonStyle(.plain).help(words("Show project details")).accessibilityLabel(words("Show project details"))
            }
        }.padding(.horizontal, 24).frame(height: 55)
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
        }
    }
}
