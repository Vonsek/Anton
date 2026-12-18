import SwiftUI
import JarvisKit

/// One chat: bubbles, approvals for this team on top, "tänker…" while the lead works and the
/// composer pinned at the bottom.
struct ChatView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let chat: ChatID
    @State private var atBottom = true
    @State private var editing: ThreadLine?
    @State private var revised = ""
    @State private var saving = false
    @State private var showingGoal = false

    private var lines: [ThreadLine] { model.state.lines(for: chat) }
    private var busy: Bool { Present.isBusy(chat, state: model.state.snapshot) }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 23) {
                    ForEach(model.state.permissions(for: chat)) { p in
                        PermissionCard(permission: p, teamName: title)
                            .padding(12)
                            .background(ChatPalette.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    }
                    if model.state.isLoading(chat) && lines.isEmpty {
                        ProgressView().padding(.top, 40)
                    } else if lines.isEmpty {
                        Text("Inga meddelanden än. Skriv något nedan.")
                            .foregroundStyle(.secondary)
                            .padding(.top, 40)
                    }
                    ForEach(lines) { line in
                        Bubble(line: line)
                            .contextMenu {
                                if !line.isPending {
                                    if line.isMine && line.messageID != nil {
                                        Button("Redigera") {
                                            revised = line.text
                                            editing = line
                                        }
                                    } else if !line.isMine {
                                        Button("Svara") {
                                            let quote = line.text.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ").prefix(140)
                                            model.drafts[chat] = "> \(line.sender): \(quote)\n\n" + model.draft(chat)
                                        }
                                    }
                                }
                            }
                            .transition(.asymmetric(insertion: .opacity.combined(with: .offset(y: 20)), removal: .identity))
                    }
                    if busy {
                        ThinkingRow(name: chat == .jarvis ? "Anton" : "Lead")
                    }
                    Color.clear
                        .frame(height: 1)
                        .id("bottom")
                        .onAppear { atBottom = true }
                        .onDisappear { atBottom = false }
                }
                .animation(reduceMotion || !atBottom ? nil : .easeOut(duration: 0.38), value: lines.last?.id)
                .padding(.horizontal, 16)
                .padding(.top, 8)
            }
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            .refreshable { await model.refresh() }
            .onChange(of: lines.last?.id) { _, _ in
                // Someone reading older messages stays put; at the bottom, follow new ones.
                if atBottom || lines.last?.isPending == true { scrollToBottom(proxy) }
            }
            .onChange(of: busy) { _, _ in
                if atBottom { scrollToBottom(proxy) }
            }
        }
        .background(ChatPalette.paper.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: 0) {
                if case .team(let id) = chat, Present.isStopped(chat, state: model.state.snapshot) {
                    StoppedNotice(team: id)
                }
                Composer(chat: chat)
            }
        }
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if case .team = chat {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Mål") { showingGoal = true }
                }
            }
            ToolbarItem(placement: .principal) {
                HStack(spacing: 4) {
                    if chat == .jarvis {
                        Button {
                            Task { await model.toggleRecording(for: .jarvis) }
                        } label: {
                            Horizon(compact: true).frame(width: 55, height: 44)
                        }
                        .disabled(model.isTranscribing)
                        .accessibilityLabel(model.isRecording ? "Sluta spela in och skicka" : "Prata med Anton")
                    }
                    VStack(alignment: .leading, spacing: 0) {
                        Text(chat == .jarvis ? "Anton" : "\(title) · Lead")
                            .font(.headline)
                            .lineLimit(1)
                        let status = Present.status(for: chat, state: model.state.snapshot)
                        if !status.isEmpty {
                            Text(status)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                    .accessibilityElement(children: .combine)
                }
            }
        }
        .sheet(isPresented: $showingGoal) {
            NavigationStack {
                Group {
                    if case .team(let id) = chat, let team = model.state.detail, team.id == id {
                        ProjectGoal(team: team)
                    } else {
                        Text("Väntar på projektet från datorn.")
                    }
                }
                .navigationTitle(title)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar { Button("Stäng") { showingGoal = false } }
            }
        }
        .sheet(item: $editing) { line in
            NavigationStack {
                VStack(alignment: .leading) {
                    Text("Ändrar historiken. Tidigare arbete körs inte om.").foregroundStyle(.secondary)
                    TextEditor(text: $revised).disabled(saving)
                }
                .padding()
                .navigationTitle("Redigera")
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Avbryt") { editing = nil }.disabled(saving)
                    }
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Spara") {
                            saving = true
                            Task {
                                if await model.edit(chat, line: line, text: revised) { editing = nil }
                                saving = false
                            }
                        }
                        .disabled(saving || revised.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                }
            }
            .interactiveDismissDisabled(saving)
        }
        .onAppear { model.open(chat) }
        .onDisappear { model.close(chat) }
    }

    private var title: String {
        Present.title(for: chat, state: model.state.snapshot, detail: model.state.detail)
    }

    private func scrollToBottom(_ proxy: ScrollViewProxy) {
        withAnimation(reduceMotion ? nil : .easeOut(duration: 0.24)) {
            proxy.scrollTo("bottom", anchor: .bottom)
        }
    }
}

private struct ProjectGoal: View {
    let team: TeamDetail
    @Environment(\.accessibilityReduceMotion) private var reduced
    @State private var appeared = false

    var body: some View {
        if let goal = team.goal {
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    HStack(spacing: 20) {
                        ZStack {
                            Circle().stroke(ChatPalette.surface, lineWidth: 7)
                            Circle()
                                .trim(from: 0, to: appeared ? CGFloat(goal.percent ?? 0) / 100 : 0)
                                .stroke(ChatPalette.action, style: StrokeStyle(lineWidth: 7, lineCap: .round))
                                .rotationEffect(.degrees(-90))
                                .animation(reduced ? nil : .easeOut(duration: 0.7), value: appeared)
                                .animation(reduced ? nil : .easeOut(duration: 0.4), value: goal.percent)
                            Text(goal.percent.map { "\($0)%" } ?? "–").font(.title2.bold())
                        }.frame(width: 92, height: 92)
                        VStack(alignment: .leading) {
                            Text("\(goal.done) av \(goal.total) klara").font(.headline)
                            Text("Hela projekttavlan. Test och drift bekräftas separat.")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    if team.roadmapError {
                        Text("Kunde inte läsa milstolparna.").foregroundStyle(.secondary)
                    } else if let plan = team.roadmap {
                        milestones(plan)
                    }
                    stage("Pågår", "inprogress", goal.working, ChatPalette.action)
                    stage("Granskas", "review", goal.review, .blue)
                    stage("Planerat", "todo", goal.planned, .secondary)
                    stage("Klart på tavlan", "done", goal.done, .green)
                }.padding(24)
            }
            .background(ChatPalette.paper)
            .onAppear { appeared = true }
        } else {
            Text("Målstatus saknas på datorn.")
        }
    }

    private func milestones(_ plan: NamedRoadmap) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(plan.title).font(.title2.bold())
            Text("\(plan.done) av \(plan.total) klara på tavlorna").foregroundStyle(.secondary)
            ForEach(plan.milestones.indices, id: \.self) { i in
                let item = plan.milestones[i]
                VStack(alignment: .leading, spacing: 8) {
                    Text(item.title).font(.headline)
                    ProgressView(value: Double(item.done), total: Double(max(1, item.tasks.count)))
                        .tint(ChatPalette.action)
                        .animation(reduced ? nil : .easeOut(duration: 0.4), value: item.done)
                    Text(item.acceptance).font(.subheadline).foregroundStyle(.secondary)
                    ForEach(item.tasks.indices, id: \.self) { index in
                        let step = item.tasks[index]
                        let status = ["todo":"Att göra", "in_progress":"Pågår", "review":"Granskas", "done":"Klart på tavlan"][step.status] ?? "Saknas"
                        Text(step.title)
                        Text("\(step.team) #\(step.number) · \(step.owner ?? "Ej tilldelad") · \(status)")
                            .font(.caption).foregroundStyle(.secondary)
                        if let sha = step.testedRevision {
                            Text("Testad \(sha.prefix(8)) · \(step.running == true ? "I drift" : "Drift ej bekräftad")")
                                .font(.caption).foregroundStyle(.secondary)
                        } else {
                            Text("Test och drift ej bekräftade").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
                Divider()
            }
        }
    }

    private func stage(_ label: String, _ state: String, _ count: Int, _ color: Color) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Circle().fill(color).frame(width: 10, height: 10)
                Text(label).font(.headline)
                Spacer()
                Text("\(count)").monospacedDigit()
            }
            if state == "done" {
                Text("Listan visar senaste dygnet.").font(.caption).foregroundStyle(.secondary)
            }
            ForEach(team.tasks.filter { $0.status == state }, id: \.number) { task in
                VStack(alignment: .leading) {
                    Text(task.title)
                    Text("#\(task.number) · \(task.who ?? "Ej tilldelad")")
                        .font(.caption).foregroundStyle(.secondary)
                }.padding(.leading, 18)
            }
        }
    }
}

struct Bubble: View {
    let line: ThreadLine

    var body: some View {
        HStack {
            if line.isMine { Spacer(minLength: 48) }
            VStack(alignment: .leading, spacing: 7) {
                HStack(spacing: 6) {
                    if !line.isMine && line.sender == "Anton" {
                        GlodPoster().frame(width: 44).mask { DiskMask() }
                    }
                    Text(meta)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Text(Self.render(line.text))
                    .font(.custom("Manrope-Medium", size: line.isMine ? 16 : 17, relativeTo: .body))
                    .lineSpacing(line.isMine ? 1 : 4)
                    .textSelection(.enabled)
            }
            .padding(.horizontal, line.isMine ? 14 : 0)
            .padding(.vertical, line.isMine ? 10 : 4)
            .background(
                line.isMine ? ChatPalette.bubble : Color.clear,
                in: UnevenRoundedRectangle(topLeadingRadius: 20, bottomLeadingRadius: 20, bottomTrailingRadius: 5, topTrailingRadius: 20)
            )
            .opacity(line.isPending ? 0.65 : 1)
            if !line.isMine { Spacer(minLength: 0) }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(line.sender): \(line.text)")
        .accessibilityValue(line.isPending ? "Skickas" : Present.ago(line.at, now: AppModel.nowMs()))
    }

    private var meta: String {
        line.isPending ? "\(line.sender) · skickas…" : "\(line.sender) · \(Present.ago(line.at, now: AppModel.nowMs()))"
    }

    /// Agents write light markdown (bold, code, links); show it, keep line breaks.
    static func render(_ text: String) -> AttributedString {
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        return (try? AttributedString(markdown: text, options: options)) ?? AttributedString(text)
    }
}

struct ThinkingRow: View {
    let name: String
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        HStack {
            HStack(spacing: 8) {
                Image(systemName: "ellipsis")
                    .symbolEffect(.variableColor.iterative, options: .repeating, isActive: !reduceMotion)
                    .foregroundStyle(ChatPalette.action)
                Text("\(name) tänker…")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .foregroundStyle(ChatPalette.action)
            Spacer()
        }
        .accessibilityElement(children: .combine)
    }
}

struct StoppedNotice: View {
    @Environment(AppModel.self) private var model
    let team: String

    var body: some View {
        HStack(spacing: 10) {
            Text("Teamet är avstängt. Det du skriver väntar tills det startar.")
                .font(.footnote)
                .foregroundStyle(.secondary)
            Spacer(minLength: 4)
            Button("Starta") { Task { await model.start(team: team) } }
                .buttonStyle(.bordered)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(.bar)
    }
}
