import SwiftUI
import JarvisKit
import UniformTypeIdentifiers

struct PairWindow: View {
    @ObservedObject var model: Workspace
    @Environment(\.words) var words
    @State private var privateLink = ""

    var body: some View {
        VStack(spacing: 0) {
            HStack { Spacer(); LanguagePicker() }.padding(24)
            Spacer(minLength: 10)
            Horizon(phase: model.working ? "Tänker" : nil)
                .frame(width: 212, height: 170).accessibilityHidden(true)
            Text("Anton").font(.custom(Typography.headingName, size: 62)).padding(.bottom, 14)
            Text(words("Connect to your Windows PC")).font(.title2.weight(.semibold))
            Text(words("On Windows, open Settings and choose Connections. Copy the private link and paste it here."))
                .multilineTextAlignment(.center).foregroundStyle(.secondary).lineSpacing(3)
                .fixedSize(horizontal: false, vertical: true).frame(maxWidth: 430).padding(.top, 8)
            HStack(spacing: 12) {
                Image(systemName: "link").foregroundStyle(.secondary)
                SecureField(words("Private link"), text: $privateLink).textFieldStyle(.plain)
                    .onSubmit { connect() }.disabled(model.working)
                if model.working {
                    ProgressView().controlSize(.small)
                } else {
                    Button(words("Connect")) { connect() }.buttonStyle(.borderedProminent)
                        .controlSize(.large).disabled(privateLink.isEmpty)
                }
            }
            .padding(.leading, 14).padding(.trailing, 5).padding(.vertical, 5)
            .background(.regularMaterial, in: .rect(cornerRadius: 13))
            .overlay(RoundedRectangle(cornerRadius: 13).stroke(.primary.opacity(0.13)))
            .frame(width: 450).padding(.top, 24)
            Label(words("The link stays in the Keychain on this Mac."), systemImage: "lock")
                .font(.callout).foregroundStyle(.secondary).padding(.top, 12)
            Spacer(minLength: 16)
            Spacer(minLength: 10)
        }
    }

    private func connect() {
        let link = privateLink
        privateLink = ""
        Task { await model.pair(link) }
    }
}

/// A lazy row can be created outside the viewport. Only its last line appearing
/// in the active window means a new reply has been seen.
private struct VisibleReply: View {
    @ObservedObject var model: Workspace
    let chat: ChatID
    let message: String
    @Environment(\.scenePhase) private var phase
    @Environment(\.controlActiveState) private var window
    @State private var visible = false

    var body: some View {
        let active = visible && phase == .active && window == .key
        Color.clear
            .onGeometryChange(for: Bool.self) { proxy in
                let frame = proxy.frame(in: .scrollView)
                let height = proxy.bounds(of: .scrollView)?.height ?? 0
                return height > 0 && frame.maxY > 0 && frame.maxY <= height + 1
            } action: { visible = $0 }
            .task(id: active ? model.state.snapshot?.now : nil) {
                guard active else { return }
                await model.readVisible(message, in: chat)
            }
    }
}

struct Conversation: View {
    @ObservedObject var model: Workspace
    @Environment(\.words) var words
    @Environment(\.colorScheme) var scheme
    @Environment(\.accessibilityReduceMotion) var reduced
    @FocusState private var typing: Bool
    @State private var files = false
    @State private var fileDestination: Workspace.DraftDestination?
    @State private var follow = true
    @State private var dropping = false
    private var palette: Palette { Palette(dark: scheme == .dark) }
    private var selected: TeamSummary? {
        model.state.teamID(for: model.chat).flatMap { model.state.snapshot?.team($0) }
    }

    var body: some View {
        VStack(spacing: 0) {
            if let request = model.approval {
                PermissionView(request: request, model: model).padding(.bottom, 10)
            } else if let issue = model.directInterruption {
                HStack(spacing: 12) {
                    Image(systemName: issue.paused ? "pause.circle.fill" : "exclamationmark.circle.fill")
                        .font(.title2).foregroundStyle(palette.copper).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(words(issue.paused ? "Paused" : "Needs your attention")).font(.headline)
                        if let detail = reason(issue) {
                            Text(verbatim: detail).textSelection(.enabled)
                                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    Spacer(minLength: 0)
                    Button(words(issue.actionTitle)) { Task { await model.retry(issue) } }
                        .disabled(!model.canRetry)
                        .waitForRetryReview(issue)
                }
                .padding(14).background(palette.copper.opacity(0.09), in: .rect(cornerRadius: 14))
                .padding(.bottom, 10)
            }
            if !model.currentQuestions.isEmpty {
                OwnerQuestionsView(model: model).padding(.bottom, 10)
            }
            if model.state.isLoading(model.chat) {
                Spacer()
                ProgressView().controlSize(.small)
                Spacer()
            } else if model.lines.isEmpty {
                Spacer(minLength: 14)
                Horizon(phase: selected?.phase).frame(width: 224, height: 179).accessibilityHidden(true)
                Text(words("What would you like to do?"))
                    .font(.custom(Typography.headingName, size: 43)).multilineTextAlignment(.center)
                    .minimumScaleFactor(0.7).lineLimit(2).padding(.bottom, 30)
            } else {
                history.id(model.pageID).id(model.chat)
                if model.readingHistory {
                    HStack(spacing: 12) {
                        if model.hasNewer {
                            Button(words("Newer messages")) { Task { await model.newer() } }
                                .disabled(!model.online || model.loadingHistory || model.working)
                        }
                        Button(words("Latest message")) { follow = true; model.showLatest() }
                    }.controlSize(.regular).padding(.bottom, 8)
                }
            }
            if let live = words.live(model.chat, in: model.state.current) {
                HStack {
                    Horizon(phase: selected?.phase ?? "Tänker").frame(width: 38, height: 30)
                    LiveLine(model: model, text: live)
                    Spacer()
                    if let shown = model.stopTarget {
                        StopWorkButton(model: model, shown: shown)
                    }
                }.padding(.bottom, 10)
            }
            if let shown = model.startTarget {
                HStack {
                    Text(words("Start the project to send a message.")).foregroundStyle(.secondary)
                    Button(words("Start")) { Task { await model.startProject(shown) } }
                        .disabled(!model.online || model.working || model.state.failures > 0)
                }
            } else {
                composer
            }
            if model.lines.isEmpty && !model.state.isLoading(model.chat) { Spacer() }
        }
        .padding(.horizontal, 34).padding(.bottom, 26).frame(maxWidth: 794)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .overlay { FileCatcher(model: model, over: $dropping).allowsHitTesting(false).accessibilityHidden(true) }
        .onChange(of: model.chat) { _, _ in follow = model.returnLine == nil; typing = true }
        .fileImporter(isPresented: $files, allowedContentTypes: [.data]) { result in
            guard let destination = fileDestination else { return }
            fileDestination = nil
            model.finishAttachment(result, for: destination)
        }
    }

    private func reason(_ issue: Workspace.Interruption) -> String? {
        if let message = issue.reviewMessage { return words(message) }
        let need = model.state.urgentNeeds.first { model.listedInterruption(for: $0) == issue }
        guard let detail = need?.detail, !detail.isEmpty else {
            return issue.paused ? nil : words("The Windows PC could not perform this action.")
        }
        return words.host(detail)
    }

    private var history: some View {
        let lines = model.lines
        let latestReply = model.latestReplyID
        return ScrollViewReader { reader in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 22) {
                    if model.hasEarlier {
                        Button(words(model.loadingHistory ? "Loading…" : "Earlier messages")) {
                            Task { await model.earlier() }
                        }
                        .disabled(!model.online || model.loadingHistory || model.working)
                        .frame(maxWidth: .infinity)
                    }
                    ForEach(lines) { line in
                        message(line)
                            .opensChats(model, from: follow ? nil : line.id)
                            .background {
                                if let latestReply, latestReply == line.messageID {
                                    VisibleReply(model: model, chat: model.chat, message: latestReply)
                                }
                            }
                            .id(line.id).transition(.move(edge: .bottom).combined(with: .opacity))
                    }
                    Color.clear.frame(height: 1).id("end")
                        .onAppear { follow = true }.onDisappear { follow = false }
                }.padding(.vertical, 18)
            }
            .overlay(alignment: .bottomTrailing) {
                if !follow && !model.readingHistory {
                    Button { follow = true; reader.scrollTo("end", anchor: .bottom) } label: {
                        Image(systemName: "arrow.down.circle.fill").font(.title)
                    }.buttonStyle(.plain).accessibilityLabel(words("Latest message"))
                }
            }
            .onAppear {
                if let line = model.returnLine {
                    follow = false
                    reader.scrollTo(line, anchor: .center)
                } else {
                    reader.scrollTo("end", anchor: .bottom)
                }
            }
            .onChange(of: model.mapJump) { _, jump in
                guard let line = model.mapLine(for: jump) else { return }
                follow = false
                reader.scrollTo(line, anchor: .center)
            }
            .onChange(of: lines.last?.id) { _, _ in
                guard follow || lines.last?.isMine == true else { return }
                withAnimation(reduced ? nil : .smooth(duration: 0.28)) { reader.scrollTo("end", anchor: .bottom) }
            }
            .animation(reduced ? nil : .smooth(duration: 0.26), value: lines.last?.id)
        }
    }

    private func message(_ line: ThreadLine) -> some View {
        let content = MessageContent(line)
        return HStack(alignment: .top, spacing: 0) {
            if line.isMine { Spacer(minLength: 46) }
            VStack(alignment: line.isMine ? .trailing : .leading, spacing: 7) {
                if !line.isMine {
                    HStack(spacing: 7) {
                        if model.chat == .jarvis || model.inThread {
                            Horizon(phase: nil, still: true).frame(width: 35, height: 28)
                        }
                        Text(verbatim: model.chat == .jarvis || model.inThread
                             ? words.sender(line, in: model.chat, state: model.state.snapshot) : model.title).font(.headline)
                    }
                }
                VStack(alignment: .leading, spacing: 7) {
                    if !content.caption.isEmpty {
                        MessageBody(text: line.isMine ? content.caption : line.shown, mine: line.isMine)
                    }
                    ForEach(content.filenames.indices, id: \.self) { index in
                        HStack(spacing: 6) {
                            Image(systemName: "paperclip").foregroundStyle(.secondary)
                            Text(verbatim: content.filenames[index])
                                .lineLimit(1).truncationMode(.middle).textSelection(.enabled)
                        }
                        .font(.callout).padding(.horizontal, 9).padding(.vertical, 5)
                        .background(palette.raised, in: .rect(cornerRadius: 9))
                    }
                }
                .padding(.horizontal, line.isMine ? 16 : 0).padding(.vertical, line.isMine ? 11 : 0)
                .background(line.isMine ? palette.line : .clear, in: .rect(cornerRadius: 17))
                .opacity(line.isPending ? 0.64 : 1)
                HStack(spacing: 13) {
                    Text(Date(timeIntervalSince1970: TimeInterval(line.at) / 1000), style: .time)
                        .font(.caption.monospacedDigit())
                    if !line.isPending {
                        Button { model.draft.reply = line; typing = true } label: { Image(systemName: "arrowshape.turn.up.left") }
                            .help(words("Reply")).accessibilityLabel(words("Reply"))
                            .disabled(model.draft.editing != nil || model.working)
                        if line.isMine && line.messageID != nil {
                            Button { model.edit(line); typing = true } label: { Image(systemName: "pencil") }
                                .help(words("Edit")).accessibilityLabel(words("Edit")).disabled(model.working)
                        }
                        Button {
                            if !MessageBody.copy(content.visibleText) { model.alert = "Copy failed" }
                        } label: { Image(systemName: "doc.on.doc") }
                            .help(words("Copy")).accessibilityLabel(words("Copy"))
                    }
                }
                .buttonStyle(.plain).foregroundStyle(.secondary)
            }
            if !line.isMine { Spacer(minLength: 0) }
        }
    }

    private var composer: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let file = model.draft.file {
                preview(file.lastPathComponent, action: words("Remove attachment")) { model.draft.file = nil }
            }
            if let reply = model.draft.reply {
                preview(MessageContent(reply).visibleText, action: words("Cancel")) { model.draft.reply = nil }
            } else if let editing = model.draft.editing {
                let names = MessageContent(editing).filenames
                preview(([words("Edit")] + names).joined(separator: " · "), action: words("Cancel")) { model.cancelEdit() }
            }
            HStack(alignment: .bottom, spacing: 11) {
                Button {
                    guard let destination = model.attachmentDestination else { return }
                    fileDestination = destination
                    files = true
                } label: { Image(systemName: "paperclip").font(.title3).frame(width: 30, height: 34) }
                    .buttonStyle(.plain).disabled(model.attachmentDestination == nil).foregroundStyle(.secondary)
                    .help(words("Attach file")).accessibilityLabel(words("Attach file"))
                TextField(words("Write a message"), text: $model.draft.text, axis: .vertical)
                    .focused($typing).textFieldStyle(.plain).font(.system(size: 16)).lineLimit(1...7)
                    .frame(minHeight: 34).disabled(!model.canType).onSubmit { submit() }
                Button { submit() } label: {
                    Image(systemName: model.draft.editing == nil ? "arrow.up" : "checkmark")
                        .font(.system(size: 17, weight: .semibold)).foregroundStyle(scheme == .dark ? .black : .white)
                        .frame(width: 36, height: 36).background(palette.copper, in: Circle())
                }
                .buttonStyle(.plain).keyboardShortcut(.return, modifiers: .command)
                .opacity(model.canSend ? 1 : 0.45).disabled(!model.canSend)
                .accessibilityLabel(words(model.draft.editing == nil ? "Send" : "Save"))
            }
        }
        .padding(11).background(palette.raised, in: .rect(cornerRadius: 23))
        .overlay(RoundedRectangle(cornerRadius: 23).stroke(typing || dropping ? palette.copper.opacity(0.7) : palette.line, lineWidth: dropping ? 2 : 1))
        .shadow(color: .black.opacity(0.045), radius: 11, y: 4)
    }

    private func preview(_ text: String, action: String, clear: @escaping () -> Void) -> some View {
        HStack {
            Text(verbatim: text).lineLimit(1).foregroundStyle(.secondary)
            Spacer()
            Button(action, action: clear).buttonStyle(.plain).foregroundStyle(palette.copper).disabled(model.working)
        }.padding(.horizontal, 9)
    }

    private func submit() {
        guard model.canSend else { return }
        let target = model.draftDestination
        follow = true
        Task { await model.send(target); typing = true }
    }
}
