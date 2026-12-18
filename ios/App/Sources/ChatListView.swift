import SwiftUI
import JarvisKit

/// The whole app: Jarvis first, then each team's lead, with what needs the owner on top.
struct ChatListView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.verticalSizeClass) private var verticalSize
    @State private var path: [ChatID] = []
    @State private var showSettings = false
    @Environment(\.scenePhase) private var phase
    @State private var shared: SharedDraft?
    @State private var drafts: [SharedDraft] = []

    private func loadShared(open: Bool) {
        do {
            drafts = try SharedDraft.pending()
            if open && !showSettings && shared == nil { shared = drafts.first }
        } catch {
            model.show("Kunde inte läsa delade utkast. " + error.localizedDescription, error: true)
        }
    }

    var body: some View {
        NavigationStack(path: $path) {
            content
                .navigationTitle("Anton")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    if !drafts.isEmpty {
                        ToolbarItem(placement: .topBarTrailing) {
                            Button("Delade utkast", systemImage: "tray.full") { shared = drafts.first }
                        }
                    }
                    ToolbarItem(placement: .principal) {
                        Text("Anton").font(.custom("Manrope-Medium", size: 22, relativeTo: .title2)).bold()
                    }
                    ToolbarItem(placement: .topBarLeading) { ConnectionBadge() }
                    ToolbarItem(placement: .topBarTrailing) {
                        Button {
                            showSettings = true
                        } label: {
                            Image(systemName: "gearshape")
                        }
                        .accessibilityLabel("Inställningar")
                    }
                }
                .navigationDestination(for: ChatID.self) { chat in
                    ChatView(chat: chat)
                }
                .sheet(isPresented: $showSettings) { SettingsView() }
        }
        .sheet(item: $shared, onDismiss: { loadShared(open: false) }) { draft in
            SharedDraftView(draft: draft)
        }
        .onChange(of: phase, initial: true) { _, value in
            if value == .active { loadShared(open: true) }
        }
        .onChange(of: ShortcutNavigation.shared.route.pending, initial: true) { _, requested in
            guard requested else { return }
            var destination = path
            if ShortcutNavigation.shared.route.consume(into: &destination) {
                showSettings = false
                path = destination
            }
        }
    }

    @ViewBuilder
    private var content: some View {
        if model.state.snapshot == nil {
            switch model.state.connection {
            case .offline(let message), .refused(let message):
                ContentUnavailableView {
                    Label("Når inte datorn", systemImage: "wifi.exclamationmark")
                } description: {
                    Text(message)
                } actions: {
                    Button("Försök igen") { Task { await model.refresh() } }
                        .buttonStyle(.borderedProminent)
                }
            default:
                ProgressView("Ansluter…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        } else {
            list
        }
    }

    private var greeting: Text {
        let hour = Calendar.current.component(.hour, from: Date())
        let prefix = (5..<10).contains(hour) ? "God morgon" : (10..<18).contains(hour) ? "Hej" : "God kväll"
        let name = model.state.snapshot?.firstName ?? ""
        return Text(name.isEmpty ? "Hej, jag är " : "\(prefix), ")
            + Text(name.isEmpty ? "Anton" : name).font(.custom("InstrumentSerif-Italic", size: 45, relativeTo: .largeTitle))
            + Text(".").foregroundColor(ChatPalette.action)
    }

    private var list: some View {
        List {
            if let assistant = model.state.rows.first(where: { $0.isJarvis }) {
                VStack(spacing: 10) {
                    if verticalSize != .compact {
                        Button {
                            Task { await model.toggleRecording(for: .jarvis) }
                        } label: {
                            Horizon()
                                .frame(maxHeight: 295)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(model.isRecording ? "Sluta spela in och skicka" : "Prata med Anton")
                        .accessibilityHint("Tryck en gång för att börja och igen för att skicka")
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
                            Text(assistant.preview)
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                                .lineLimit(2)
                            HStack {
                                Text("Öppna Anton")
                                if assistant.unread > 0 { Text("(\(assistant.unread))") }
                                Image(systemName: "arrow.right")
                            }
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(ChatPalette.action)
                        }
                        .multilineTextAlignment(.center)
                    }
                    .buttonStyle(.plain)
                }
                .frame(maxWidth: .infinity)
                .padding(.bottom, 14)
                .listRowSeparator(.hidden)
                .listRowBackground(ChatPalette.paper)
            }
            if let problem = problemText {
                Section {
                    OfflineBanner(message: problem)
                }
            }
            if !model.state.urgentNeeds.isEmpty {
                Section {
                    ForEach(model.state.urgentNeeds) { need in
                        NeedCard(need: need)
                            .listRowBackground(ChatPalette.surface)
                    }
                } header: {
                    Text("Behöver dig (\(model.state.urgentNeeds.count))")
                }
            }
            let threads = model.state.rows.filter { !$0.isJarvis }
            if !threads.isEmpty {
                Section {
                    ForEach(threads) { row in
                        NavigationLink(value: row.id) {
                            ChatRowView(row: row)
                        }
                        .listRowBackground(ChatPalette.paper)
                    }
                } header: {
                    Text("Andra trådar")
                        .font(.custom("Manrope-Medium", size: 19, relativeTo: .title3)).bold()
                        .textCase(nil)
                        .foregroundStyle(.primary)
                }
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            Composer(chat: .jarvis)
        }
        .onChange(of: model.sendCount) { _, _ in
            if path.isEmpty { path.append(.jarvis) }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(ChatPalette.paper)
        .refreshable { await model.refresh() }
    }

    private var problemText: String? {
        switch model.state.connection {
        case .offline(let m), .refused(let m): return m
        default: return nil
        }
    }
}

struct ConnectionBadge: View {
    @Environment(AppModel.self) private var model

    private var color: Color {
        switch model.state.connection {
        case .online: return .green
        case .connecting: return .gray
        case .offline: return .red
        case .refused: return .orange
        }
    }

    private var text: String {
        switch model.state.connection {
        case .online: return "Live"
        case .connecting: return "Ansluter…"
        case .offline: return "Når inte datorn"
        case .refused: return "Nekad"
        }
    }

    var body: some View {
        HStack(spacing: 6) {
            Circle().fill(color).frame(width: 8, height: 8)
            Text(text).font(.footnote).foregroundStyle(.secondary)
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Anslutning: \(text)")
    }
}

struct OfflineBanner: View {
    @Environment(AppModel.self) private var model
    let message: String

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label(message, systemImage: "wifi.exclamationmark")
                .foregroundStyle(.primary)
            HStack {
                Button("Försök igen") { Task { await model.refresh() } }
                    .buttonStyle(.bordered)
                if case .refused = model.state.connection {
                    Button("Koppla om") { model.unpair() }
                        .buttonStyle(.bordered)
                }
            }
        }
        .padding(.vertical, 4)
    }
}

struct ChatRowView: View {
    let row: ChatRow
    @ScaledMetric(relativeTo: .body) private var avatarSize: CGFloat = 46

    var body: some View {
        HStack(spacing: 12) {
            Avatar(name: row.name, isJarvis: row.isJarvis, status: row.status, busy: row.busy, size: avatarSize)
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline) {
                    Text(row.name)
                        .font(.headline)
                        .lineLimit(1)
                    Spacer(minLength: 8)
                    if let time = row.time {
                        Text(Present.ago(time, now: AppModel.nowMs()))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                HStack(alignment: .firstTextBaseline) {
                    Text(row.preview)
                        .font(.subheadline)
                        .foregroundStyle(row.busy ? ChatPalette.action : .secondary)
                        .lineLimit(2)
                    Spacer(minLength: 8)
                    if row.unread > 0 {
                        Text("\(row.unread)")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(ChatPalette.onAction)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(ChatPalette.action, in: Capsule())
                    }
                }
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(accessibilityText)
    }

    private var accessibilityText: String {
        var parts = [row.name]
        if row.unread > 0 { parts.append("\(row.unread) olästa") }
        parts.append(row.busy ? "tänker" : row.preview)
        return parts.joined(separator: ", ")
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
