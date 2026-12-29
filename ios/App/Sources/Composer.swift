import PhotosUI
import SwiftUI
import UIKit
import JarvisKit

/// Attachment, mic, text and send, pinned at the bottom within thumb reach. The
/// draft belongs to one conversation. Its host copy is only confirmed by a receipt.
struct Composer: View {
    @Environment(AppModel.self) private var model
    @EnvironmentObject private var desk: Workspace
    @Environment(\.words) private var words
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let chat: ChatID
    var onSend: () -> Void = {}
    @FocusState private var focused: Bool
    @State private var choosingFile = false
    @State private var choosingPhoto = false
    @State private var photo: PhotosPickerItem?
    @State private var destination: Workspace.DraftDestination?
    @State private var sent = 0
    @ScaledMetric(relativeTo: .body) private var buttonSize: CGFloat = 44

    /// While a screen slides in, the model can still be on the previous chat.
    private var current: Bool { desk.chat == chat }
    private var draft: Draft { current ? desk.draft : Draft() }
    private var canSend: Bool { current && desk.canSend && !recordingHere }
    private var recordingHere: Bool { model.isRecording && model.recordingChat == chat }
    private var text: Binding<String> {
        Binding(get: { draft.text }, set: { if current { desk.draft.text = $0 } })
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if !model.isTranscribing {
                ForEach(model.unsentVoice.filter { desk.recordingRow(for: $0.chat) == chat }) { unsent($0) }
            }
            if let file = draft.file {
                chip(file.lastPathComponent, icon: "paperclip", action: words("Remove attachment")) { desk.draft.file = nil }
            }
            if let reply = draft.reply {
                chip(MessageContent(reply).visibleText, icon: "arrowshape.turn.up.left", action: words("Cancel")) { desk.draft.reply = nil }
            } else if draft.editing != nil {
                chip(words("Editing only changes the history"), icon: "pencil", action: words("Cancel")) { desk.cancelEdit() }
            }
            HStack(alignment: .bottom, spacing: 4) {
                attachButton
                micButton
                TextField(words("Write a message"), text: text, axis: .vertical)
                    .font(.custom("Manrope-Medium", size: 16, relativeTo: .body))
                    .lineLimit(1...6)
                    .focused($focused)
                    .padding(.vertical, 11)
                    .disabled(!current || !desk.canType)
                Button { submit() } label: {
                    Image(systemName: draft.editing == nil ? "arrow.up" : "checkmark")
                        .font(.body.weight(.semibold))
                        .frame(width: buttonSize, height: buttonSize)
                        .background(ChatPalette.action.opacity(canSend ? 1 : 0.45), in: Circle())
                        .foregroundStyle(ChatPalette.onAction)
                }
                .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: canSend)
                .disabled(!canSend)
                .accessibilityLabel(words(draft.editing == nil ? "Send" : "Save"))
            }
        }
        .padding(7)
        .background(ChatPalette.surface, in: RoundedRectangle(cornerRadius: 30, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 30, style: .continuous)
                .stroke(focused ? ChatPalette.action : ChatPalette.edge, lineWidth: focused ? 1.5 : 1)
                .allowsHitTesting(false)
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: focused)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(ChatPalette.paper)
        .sensoryFeedback(.impact(weight: .light), trigger: sent)
        .sensoryFeedback(.start, trigger: model.isRecording)
        .fileImporter(isPresented: $choosingFile, allowedContentTypes: [.data]) { result in
            finish(result)
        }
        .photosPicker(isPresented: $choosingPhoto, selection: $photo, matching: .images)
        .onChange(of: photo) { _, item in
            guard let item else { return }
            photo = nil
            Task { finish(await PhotoFile.write(item)) }
        }
    }

    private func submit() {
        guard canSend else { return }
        let target = desk.draftDestination
        sent += 1
        onSend()
        Task { await desk.send(target) }
    }

    /// A picker can finish after the owner has moved on. The model compares the
    /// draft that opened it before anything is attached.
    private func finish(_ result: Result<URL, Error>) {
        guard let destination else { return }
        self.destination = nil
        desk.finishAttachment(result, for: destination)
    }

    private var attachButton: some View {
        Menu {
            Button(words("Photo library"), systemImage: "photo") { choose { choosingPhoto = true } }
            Button(words("Attach file"), systemImage: "folder") { choose { choosingFile = true } }
        } label: {
            Image(systemName: "paperclip")
                .font(.body.weight(.medium))
                .frame(width: buttonSize, height: buttonSize)
                .contentShape(Rectangle())
        }
        .foregroundStyle(.primary)
        .disabled(!current || desk.attachmentDestination == nil)
        .accessibilityLabel(words("Attach file"))
    }

    private func choose(_ present: () -> Void) {
        guard current, let target = desk.attachmentDestination else { return }
        destination = target
        present()
    }

    private func unsent(_ voice: UnsentVoice) -> some View {
        HStack(spacing: 8) {
            let missing = desk.missingRecordingSource(voice.chat)
            let reason = missing ? "The conversation no longer exists" : "The thread is archived"
            Image(systemName: "waveform").foregroundStyle(ChatPalette.action).accessibilityHidden(true)
            Text(words("Voice") + (voice.chat == chat ? "" : " · " + words(reason)))
                .font(.footnote).lineLimit(2)
            Spacer(minLength: 0)
            if missing {
                Button(words("Refresh")) { Task { await desk.refresh() } }
                    .font(.footnote).buttonStyle(.bordered)
            } else {
                Button(words("Try again")) {
                    guard let target = desk.transcriptionDestination(for: voice.chat) else { return }
                    Task { await model.transcribe(voice, for: target) }
                }
                .font(.footnote).buttonStyle(.bordered)
                .disabled(desk.transcriptionDestination(for: voice.chat) == nil || model.isRecording)
            }
            Button { model.discard(voice) } label: {
                Image(systemName: "xmark").frame(width: buttonSize, height: 32).contentShape(Rectangle())
            }
            .accessibilityLabel(words("Remove attachment"))
        }
        .padding(.leading, 12)
    }

    private func chip(_ text: String, icon: String, action: String, clear: @escaping () -> Void) -> some View {
        HStack(spacing: 8) {
            Image(systemName: icon).foregroundStyle(ChatPalette.action).accessibilityHidden(true)
            Text(verbatim: text).font(.footnote).lineLimit(1).truncationMode(.middle)
            Spacer(minLength: 0)
            Button(action: clear) {
                Image(systemName: "xmark").frame(width: buttonSize, height: 32).contentShape(Rectangle())
            }
            .disabled(desk.working)
            .accessibilityLabel(action)
        }
        .padding(.leading, 12)
    }

    private var micButton: some View {
        Button {
            focused = false
            model.toggleRecording(for: chat)
        } label: {
            ZStack {
                if model.isTranscribing {
                    ProgressView()
                } else {
                    Image(systemName: recordingHere ? "stop.fill" : "mic")
                        .font(.body.weight(.medium))
                }
            }
            .frame(width: buttonSize, height: buttonSize)
            .background(recordingHere ? Color.red : Color.clear, in: Circle())
            .foregroundStyle(recordingHere ? Color.white : Color.primary)
        }
        .disabled(model.isTranscribing || (model.isRecording && !recordingHere) || (!recordingHere && !desk.online))
        .accessibilityLabel(words(recordingHere ? "Stop and send" : model.isTranscribing ? "Transcribing…" : "Talk to Anton"))
    }
}

/// The host's tools read JPEG and PNG. Other phone formats are converted first.
private enum PhotoFile {
    static func write(_ item: PhotosPickerItem) async -> Result<URL, Error> {
        do {
            guard var data = try await item.loadTransferable(type: Data.self) else { throw FileProblem.invalid }
            var type = "png"
            if !data.starts(with: [0x89, 0x50, 0x4E, 0x47]) {
                type = "jpg"
                if !data.starts(with: [0xFF, 0xD8]) {
                    guard let jpeg = UIImage(data: data)?.jpegData(compressionQuality: 0.9) else { throw FileProblem.invalid }
                    data = jpeg
                }
            }
            let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let file = folder.appendingPathComponent("photo." + type)
            try data.write(to: file, options: .completeFileProtection)
            return .success(file)
        } catch {
            return .failure(error)
        }
    }
}
