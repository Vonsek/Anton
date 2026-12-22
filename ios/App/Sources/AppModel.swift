import Observation
import SwiftUI
import UIKit
import JarvisKit

struct Toast: Equatable {
    let id = UUID()
    var text: String
    var isError: Bool
}

/// The phone's own parts: polling, voice, notifications and shared drafts. The
/// conversation itself lives in `Workspace`, the same tested model as the Mac app.
@MainActor
@Observable
final class AppModel {
    let desk = Workspace(vault: PhoneVault(), transport: WindowsHost())
    let publicStatus = StatusPublisher()
    let attention = AttentionNotifier()
    let speaker = ReplySpeaker()
    var toast: Toast?
    private(set) var isRecording = false
    private(set) var isTranscribing = false
    private(set) var recordingChat: ChatID?

    @ObservationIgnored private let recorder = Recorder()

    init() {
        attention.onDeny { [desk] id in await desk.denyFromNotification(id) }
    }

    var words: Words { Words(UserDefaults.standard.string(forKey: "language") ?? "en") }

    // MARK: - Polling

    /// Runs only while the app is on screen. A failing host is asked less often.
    func poll() async {
        await desk.restore()
        while !Task.isCancelled {
            if !isRecording {
                await desk.refresh()
                publish()
            }
            do { try await Task.sleep(for: .seconds(min(15, 2 + desk.state.failures * 2))) }
            catch { return }
        }
    }

    private var current: JarvisState? {
        guard desk.paired, desk.online, desk.state.failures == 0 else { return nil }
        return desk.state.snapshot
    }

    private func publish() {
        guard !Task.isCancelled, let snapshot = current else { return }
        publicStatus.publish(snapshot)
        attention.see(snapshot)
        let reply = desk.latestReplyID.flatMap { id in desk.lines.last { $0.messageID == id } }
        speaker.observe(reply, in: desk.chat, language: words.choice.id)
    }

    /// iOS decides when this runs. It reads the state once and never sends anything.
    func checkInBackground() async {
        guard attention.enabled else { return }
        attention.schedule()
        if desk.paired { await desk.refresh() } else { await desk.restore() }
        guard !Task.isCancelled, let snapshot = current else { return }
        publicStatus.publish(snapshot)
        await attention.notify(snapshot, words: words)
    }

    /// Nothing about the previous computer stays in the widget or notifications.
    func disconnected() {
        cancelRecording()
        speaker.stop()
        publicStatus.setEnabled(false)
        attention.forget()
    }

    // MARK: - Shared drafts

    /// The draft's own ID follows it through every retry and restart, so the
    /// host can recognize a file or message it has already accepted.
    func sendShared(_ draft: SharedDraft, message: String) async throws {
        guard let service = desk.service, let id = UUID(uuidString: draft.id) else { throw JarvisError.unauthorized }
        let connection = desk.connectionID
        var files: [String]?
        if let name = draft.name {
            let source = UploadSource(identity: .init(name: name, digest: Data()),
                                      bytes: try Data(contentsOf: draft.file, options: .mappedIfSafe))
            files = [try await service.upload(source, to: .jarvis, id: id).path]
        }
        guard connection == desk.connectionID else { throw JarvisError.unauthorized }
        let text = [message, draft.text].filter { !$0.isEmpty }.joined(separator: "\n")
        try await service.action(service.api.say(text, to: .jarvis, files: files, deliveryID: id))
        guard connection == desk.connectionID else { return }
        ShortcutNavigation.shared.route.request()
        await desk.refresh()
    }

    // MARK: - Voice

    func recordingLevel() -> Double {
        isRecording ? recorder.level() : 0
    }

    /// Tap once to start talking, tap again to send what was said.
    func toggleRecording(for chat: ChatID) async {
        if isRecording {
            await finishRecording()
            return
        }
        guard !isTranscribing, desk.paired else { return }
        speaker.stop()
        do {
            try await recorder.start()
            isRecording = true
            recordingChat = chat
        } catch {
            show(words("Cannot access the microphone"), error: true)
        }
    }

    func cancelRecording() {
        guard isRecording else { return }
        recorder.cancel()
        isRecording = false
        recordingChat = nil
    }

    private func finishRecording() async {
        let chat = recordingChat
        isRecording = false
        recordingChat = nil
        guard let chat, let service = desk.service, let audio = recorder.stop() else { return }
        guard audio.seconds >= 0.5 else {
            show(words("The recording was too short. Try again."), error: true)
            return
        }
        let connection = desk.connectionID
        isTranscribing = true
        defer { isTranscribing = false }
        do {
            let wav = try WAV.canonical(audio.data)
            let reply = try await service.decode(VoiceReply.self, service.api.voice(wav: wav))
            guard connection == desk.connectionID else { return }
            let text = reply.text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else {
                show(words("No speech was heard. Try again."), error: true)
                return
            }
            show(words("You") + " · " + text)
            await desk.dictate(text, into: chat)
        } catch {
            show(words(JarvisError.wrap(error).message), error: true)
        }
    }

    // MARK: - Toasts

    func show(_ text: String, error: Bool = false) {
        toast = Toast(text: text, isError: error)
        UIAccessibility.post(notification: .announcement, argument: text)
    }
}
