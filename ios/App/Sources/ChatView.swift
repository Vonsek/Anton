import SwiftUI
import UIKit
import JarvisKit

/// One conversation: what needs an answer on top, the messages, a live line while
/// Anton works and the composer pinned at the bottom.
struct ChatView: View {
    @Environment(AppModel.self) private var model
    @EnvironmentObject private var desk: Workspace
    @Environment(\.words) private var words
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let chat: ChatID
    @State private var atBottom = true
    @State private var showingGoal = false
    @State private var archiving: String?
    private var archive: Archiving { Archiving(model: desk, question: $archiving) }

    private var snapshot: JarvisState? { desk.state.current }

    var body: some View {
        Group {
            if desk.chat == chat {
                conversation
            } else {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(ChatPalette.paper.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: 0) {
                if desk.chat == chat { notices }
                Composer(chat: chat) { atBottom = true }
            }
            .background(ChatPalette.paper)
        }
        .navigationBarTitleDisplayMode(.inline)
        .solidBar()
        .toolbar { header }
        .modifier(ArchiveQuestion(model: desk, question: $archiving, archived: model.discardVoice))
        .sheet(isPresented: $showingGoal) {
            NavigationStack {
                ProjectPanel(model: desk)
                    .navigationTitle(words.title(chat, in: snapshot))
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar { Button(words("Close")) { showingGoal = false } }
            }
        }
    }

    /// The line above the composer says what happens now, so the title does not repeat it.
    private var subtitle: String {
        guard desk.online else { return words(desk.refusal ?? "Offline") }
        guard words.live(chat, in: snapshot) != nil else { return words.status(chat, in: snapshot) }
        return chat.teamID.flatMap { snapshot?.team($0)?.project } ?? words("Working")
    }

    @ToolbarContentBuilder private var header: some ToolbarContent {
        ToolbarItem(placement: .principal) {
            VStack(spacing: 0) {
                Text(verbatim: words.title(chat, in: snapshot)).font(.headline).lineLimit(1)
                Text(verbatim: subtitle)
                    .font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            .accessibilityElement(children: .combine)
        }
        if desk.chat == chat {
            ToolbarItem(placement: .topBarTrailing) {
                MemoryMapButton(model: desk)
            }
        }
        if let id = chat.teamID {
            ToolbarItem(placement: .topBarTrailing) {
                if snapshot?.team(id)?.isThread == true {
                    Button(words("Archive"), systemImage: "archivebox") {
                        archive(id, asking: model.unsentVoice.contains { $0.chat == .team(id) })
                    }
                    .disabled(!desk.online || desk.working)
                } else {
                    Button(words("Goals"), systemImage: "checklist") { showingGoal = true }
                }
            }
        }
    }

    @ViewBuilder private var conversation: some View {
        if desk.state.isLoading(chat) {
            ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if desk.lines.isEmpty {
            Text(words("What would you like to do?"))
                .font(.custom("InstrumentSerif-Italic", size: 32, relativeTo: .title))
                .multilineTextAlignment(.center)
                .padding(24)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            history.id(desk.pageID)
        }
    }

    private var history: some View {
        let lines = desk.lines
        let latestReply = desk.latestReplyID
        return ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 23) {
                    if desk.hasEarlier {
                        Button(words(desk.loadingHistory ? "Loading…" : "Earlier messages")) {
                            Task { await desk.earlier() }
                        }
                        .buttonStyle(.bordered)
                        .disabled(!desk.online || desk.loadingHistory || desk.working)
                    }
                    ForEach(lines) { line in
                        Bubble(line: line, sender: words.sender(line, in: chat, state: snapshot))
                            .opensChats(desk, from: atBottom ? nil : line.id)
                            .background {
                                if let latestReply, latestReply == line.messageID {
                                    VisibleReply(chat: chat, message: latestReply)
                                }
                            }
                            .contextMenu { if !line.isPending { actions(line) } }
                            .transition(.asymmetric(insertion: .opacity.combined(with: .offset(y: 20)), removal: .identity))
                    }
                    Color.clear.frame(height: 1).id("bottom")
                        .onAppear { atBottom = true }
                        .onDisappear { atBottom = false }
                }
                .animation(reduceMotion || !atBottom ? nil : .easeOut(duration: 0.38), value: lines.last?.id)
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
            }
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            .refreshable { await desk.refresh() }
            .overlay(alignment: .bottomTrailing) {
                if !atBottom && !desk.readingHistory {
                    Button { scrollToBottom(proxy) } label: {
                        Image(systemName: "arrow.down.circle.fill").font(.title).frame(width: 44, height: 44)
                    }
                    .padding(8)
                    .accessibilityLabel(words("Latest message"))
                }
            }
            .onAppear {
                guard let line = desk.returnLine else { return }
                atBottom = false
                proxy.scrollTo(line, anchor: .center)
            }
            .onChange(of: desk.mapJump) { _, jump in
                guard desk.chat == chat, let line = desk.mapLine(for: jump) else { return }
                atBottom = false
                proxy.scrollTo(line, anchor: .center)
            }
            .onChange(of: lines.last?.id) { _, _ in
                // Someone reading older messages stays put. At the bottom, follow new ones.
                if atBottom || lines.last?.isPending == true { scrollToBottom(proxy) }
            }
        }
    }

    @ViewBuilder private func actions(_ line: ThreadLine) -> some View {
        Button(words("Reply"), systemImage: "arrowshape.turn.up.left") { desk.draft.reply = line }
            .disabled(desk.draft.editing != nil || desk.working)
        if line.isMine && line.messageID != nil {
            Button(words("Edit"), systemImage: "pencil") { desk.edit(line) }.disabled(desk.working)
        }
        Button(words("Copy"), systemImage: "doc.on.doc") {
            UIPasteboard.general.string = MessageContent(line).visibleText
        }
    }

    /// Everything here sits above the composer, within reach and never scrolled away.
    @ViewBuilder private var notices: some View {
        VStack(spacing: 8) {
            if desk.readingHistory {
                HStack {
                    if desk.hasNewer {
                        Button(words("Newer messages")) { Task { await desk.newer() } }
                            .disabled(!desk.online || desk.loadingHistory || desk.working)
                    }
                    Button(words("Latest message")) { desk.showLatest() }
                }
                .buttonStyle(.bordered)
            }
            if let request = desk.approval {
                PermissionView(request: request, model: desk)
            } else if let issue = desk.directInterruption {
                let reason = issue.reviewMessage
                    ?? desk.state.urgentNeeds.first { desk.listedInterruption(for: $0) == issue }?.detail ?? ""
                let fallback = issue.paused ? "Paused" : "Needs your attention"
                notice(reason.isEmpty ? fallback : words.host(reason), action: issue.actionTitle) { await desk.retry(issue) }
                    .disabled(desk.state.failures > 0)
                    .waitForRetryReview(issue)
            }
            if !desk.currentQuestions.isEmpty {
                OwnerQuestionsView(model: desk)
            }
            if let live = words.live(chat, in: snapshot) {
                HStack(spacing: 8) {
                    Image(systemName: "ellipsis")
                        .symbolEffect(.variableColor.iterative, options: .repeating, isActive: !reduceMotion)
                        .foregroundStyle(ChatPalette.action)
                        .accessibilityHidden(true)
                    LiveLine(model: desk, text: live).font(.subheadline)
                    Spacer(minLength: 4)
                    if let shown = desk.stopTarget {
                        StopWorkButton(model: desk, shown: shown).buttonStyle(.bordered)
                    }
                }
            }
            if let shown = desk.startTarget {
                notice("Start the project to send a message.", action: "Start") { await desk.startProject(shown) }
                    .disabled(desk.state.failures > 0)
            }
        }
        .padding(.horizontal, 16)
    }

    private func notice(_ text: String, action: String, perform: @escaping () async -> Void) -> some View {
        HStack(spacing: 10) {
            Text(words(text)).font(.footnote).foregroundStyle(.secondary)
            Spacer(minLength: 4)
            Button(words(action)) { Task { await perform() } }
                .buttonStyle(.bordered)
                .disabled(!desk.online || desk.working)
        }
    }

    private func scrollToBottom(_ proxy: ScrollViewProxy) {
        withAnimation(reduceMotion ? nil : .easeOut(duration: 0.24)) {
            proxy.scrollTo("bottom", anchor: .bottom)
        }
    }
}

/// A lazy row can be created outside the viewport. Only its last line on the
/// screen of an active app means that the owner has seen the reply.
private struct VisibleReply: View {
    @EnvironmentObject private var desk: Workspace
    @Environment(\.scenePhase) private var phase
    let chat: ChatID
    let message: String
    @State private var visible = false

    var body: some View {
        let active = visible && phase == .active
        Color.clear
            .onGeometryChange(for: Bool.self) { proxy in
                let frame = proxy.frame(in: .scrollView)
                let height = proxy.bounds(of: .scrollView)?.height ?? 0
                return height > 0 && frame.maxY > 0 && frame.maxY <= height + 1
            } action: { visible = $0 }
            .task(id: active ? desk.state.snapshot?.now : nil) {
                guard active else { return }
                await desk.readVisible(message, in: chat)
            }
    }
}

struct Bubble: View {
    @Environment(\.words) private var words
    @Environment(\.openURL) private var openURL
    let line: ThreadLine
    let sender: String

    var body: some View {
        let content = MessageContent(line)
        HStack {
            if line.isMine { Spacer(minLength: 48) }
            VStack(alignment: .leading, spacing: 7) {
                HStack(spacing: 6) {
                    if sender == "Anton" {
                        GlodPoster().frame(width: 44).mask { DiskMask() }
                    }
                    Text(verbatim: sender)
                    if line.isPending { Text(words("Sending…")) } else { Ago(at: line.at) }
                }
                .font(.caption)
                .foregroundStyle(.secondary)
                if !content.caption.isEmpty {
                    if line.isMine {
                        Text(verbatim: content.caption)
                            .font(.custom("Manrope-Medium", size: 16, relativeTo: .body))
                            .lineSpacing(1)
                            .textSelection(.enabled)
                    } else {
                        ReplyText(text: line.shown)
                    }
                }
                ForEach(content.filenames.indices, id: \.self) { index in
                    Label {
                        Text(verbatim: content.filenames[index]).lineLimit(1).truncationMode(.middle)
                    } icon: { Image(systemName: "paperclip") }
                    .font(.footnote)
                }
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
        .accessibilityElement(children: .combine)
        // VoiceOver reads the bubble as one text, so its links are actions.
        .accessibilityActions {
            let links = line.shown == line.text ? [] : MessageBlock.links(in: line.shown)
            ForEach(links.indices, id: \.self) { index in
                Button { openURL(links[index].link.url) } label: { Text(verbatim: links[index].title) }
            }
        }
    }
}

/// Agents write light markdown. Show it and keep line breaks.
struct ReplyText: View {
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(MessageBlock.parse(text).enumerated()), id: \.offset) { _, block in
                switch block {
                case .text(let text):
                    Text(MessageBlock.inline(text))
                        .font(.custom("Manrope-Medium", size: 17, relativeTo: .body))
                        .lineSpacing(4)
                case .heading(let title):
                    Text(MessageBlock.inline(title))
                        .font(.custom("Manrope-Medium", size: 19, relativeTo: .title3)).bold()
                case .code(let code):
                    ScrollView(.horizontal) {
                        Text(verbatim: code).font(.callout.monospaced()).padding(10)
                    }
                    .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
                    .background(ChatPalette.surface, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    // VoiceOver reads the bubble as one text and would leave out what is in a scroll view.
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Text(verbatim: code))
                    // Code keeps its order when the app's language is written from the right.
                    .environment(\.layoutDirection, .leftToRight)
                }
            }
        }
        .textSelection(.enabled)
    }
}

/// Relative time in the chosen language. The computer's clock can run ahead.
struct Ago: View {
    let at: Int64
    var body: some View {
        Text(min(Date(timeIntervalSince1970: Double(at) / 1000), .now), format: .relative(presentation: .named))
    }
}
