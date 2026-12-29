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
    /// Recordings that could not be written down yet. They stay until the computer
    /// has answered or the owner removes them.
    private(set) var unsentVoice: [UnsentVoice] = []

    @ObservationIgnored private let shelf = VoiceShelf(
        URL.applicationSupportDirectory.appendingPathComponent("recordings", isDirectory: true))
    @ObservationIgnored private var computer: URL?
    @ObservationIgnored private var limit: Task<Void, Never>?
    @ObservationIgnored private var requestingPermission = false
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
            let pause = desk.refusal == nil ? min(15, 2 + desk.state.failures * 2) : 30
            do { try await Task.sleep(for: .seconds(pause)) }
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

    /// Follows the paired computer. A new key for the same one changes nothing here.
    func connected(to next: URL?) {
        guard next != computer else { return }
        if computer != nil { forget() }
        computer = next
        unsentVoice = next.map { shelf.waiting(for: $0) } ?? []
    }

    /// Nothing about the previous computer stays in recordings, the widget or notifications.
    private func forget() {
        cancelRecording()
        shelf.removeAll()
        speaker.stop()
        publicStatus.setEnabled(false)
        attention.forget()
    }

    // MARK: - Shared drafts

    /// The draft's own ID follows its file through every retry and restart, and the
    /// message's ID follows its text, so the host can recognize what it already has.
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
        let delivery = API.deliveryID(of: id, text: text)
        try await service.action(service.api.say(text, to: .jarvis, files: files, deliveryID: delivery))
        guard connection == desk.connectionID else { return }
        ShortcutNavigation.shared.route.request()
        await desk.refresh()
    }

    // MARK: - Voice

    func recordingLevel() -> Double {
        isRecording ? recorder.level() : 0
    }

    /// Tap once to start talking, tap again to send what was said.
    func toggleRecording(for chat: ChatID) {
        if isRecording {
            Task { await finishRecording() }
            return
        }
        guard !isTranscribing, !requestingPermission,
              let target = desk.recordingDestination(for: chat) else { return }
        requestingPermission = true
        Task {
            defer { requestingPermission = false }
            guard target == desk.recordingDestination(for: chat) else { return }
            let allowed = await recorder.requestPermission()
            // Permission may arrive after the owner has changed chat or computer.
            guard !Task.isCancelled, !isTranscribing, target == desk.recordingDestination(for: chat),
                  let computer, desk.service?.api.pairing.baseURL == computer else { return }
            do {
                guard allowed else { throw RecorderError.denied }
                speaker.stop()
                try recorder.start()
                isRecording = true
                recordingChat = chat
                limit = Task { [weak self] in
                    try? await Task.sleep(for: .seconds(Recorder.longest))
                    if !Task.isCancelled { await self?.finishRecording(full: true) }
                }
            } catch {
                show(words("Cannot access the microphone"), error: true)
            }
        }
    }

    func cancelRecording() {
        guard isRecording else { return }
        limit?.cancel()
        recorder.cancel()
        isRecording = false
        recordingChat = nil
    }

    /// A full recording is kept but not sent, because the owner may have forgotten it.
    private func finishRecording(full: Bool = false) async {
        guard isRecording else { return }
        let chat = recordingChat
        limit?.cancel()
        isRecording = false
        recordingChat = nil
        guard let chat, let computer, let audio = recorder.stop() else { return }
        guard audio.seconds >= 0.5 else {
            show(words("The recording was too short. Try again."), error: true)
            return
        }
        do {
            let voice = shelf.keep(try WAV.canonical(audio.data), in: chat, for: computer)
            unsentVoice.append(voice)
            if full {
                show(words("The recording stopped after 10 minutes and has not been sent."))
            } else if chat == desk.chat, let target = desk.transcriptionDestination(for: chat) {
                await transcribe(voice, for: target)
            }
        } catch {
            show(words(JarvisError.wrap(error).message), error: true)
        }
    }

    func discard(_ voice: UnsentVoice) {
        shelf.remove(voice)
        unsentVoice.removeAll { $0.id == voice.id }
    }

    /// The owner has archived the thread here and agreed to lose what was not sent.
    func discardVoice(in thread: String) {
        for voice in unsentVoice where voice.chat == .team(thread) { discard(voice) }
    }

    func transcribe(_ voice: UnsentVoice, for target: Workspace.DraftDestination) async {
        // Keep the audio for an explicit retry if the owner leaves or changes the draft.
        func current() -> Bool {
            target == desk.transcriptionDestination(for: voice.chat)
                && voice.computer == desk.service?.api.pairing.baseURL
                && unsentVoice.contains(where: { $0.id == voice.id })
        }
        guard !isTranscribing, !isRecording, current(), let service = desk.service else { return }
        isTranscribing = true
        defer { isTranscribing = false }
        do {
            let reply = try await service.decode(VoiceReply.self, service.api.voice(wav: voice.wav()))
            guard current() else { return }
            let text = reply.text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else { throw JarvisError.unheard }
            discard(voice)
            if desk.chat == voice.chat { show(words("You") + " · " + text) }
            // The text is a draft from here on, so a failed send keeps it.
            await desk.dictate(text, into: voice.chat)
        } catch {
            guard current() else { return }
            let problem = JarvisError.wrap(error)
            if problem == .unheard { discard(voice) }
            show(words(problem.message), error: true)
        }
    }

    // MARK: - Toasts

    func show(_ text: String, error: Bool = false) {
        toast = Toast(text: text, isError: error)
        UIAccessibility.post(notification: .announcement, argument: text)
    }
}
