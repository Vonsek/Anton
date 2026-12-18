import Foundation
import Observation
import SwiftUI
import UIKit
import JarvisKit

struct Toast: Equatable {
    let id = UUID()
    var text: String
    var isError: Bool
}

/// The app's one source of truth. Pure state changes live in `AppReducer` (JarvisKit);
/// this class does the networking, polling and audio around it.
@MainActor
@Observable
final class AppModel {
    let publicStatus = StatusPublisher()
    private var pairingGeneration = UUID()
    private(set) var pairing: Pairing?
    private(set) var state = AppState()
    var toast: Toast?
    var drafts: [ChatID: String] = [:]
    private(set) var isRecording = false
    private(set) var isTranscribing = false
    private(set) var recordingChat: ChatID?
    /// Bumped on every send so the view can play a haptic.
    private(set) var sendCount = 0

    @ObservationIgnored private var client: APIClient?
    @ObservationIgnored private var pollTask: Task<Void, Never>?
    @ObservationIgnored private let recorder = Recorder()

    static let pollInterval: Duration = .milliseconds(2500)

    init() {
        if let p = PairingStore.load() {
            pairing = p
            client = APIClient(pairing: p)
        }
    }

    static func nowMs() -> Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    // MARK: - Polling

    func startPolling() {
        guard pollTask == nil, client != nil else { return }
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                if !self.isRecording { await self.refresh() }
                try? await Task.sleep(for: Self.pollInterval)
            }
        }
    }

    func stopPolling() {
        pollTask?.cancel()
        pollTask = nil
    }

    func refresh() async {
        guard let client else { return }
        do {
            let generation = pairingGeneration
            let snap = try await client.state()
            guard generation == pairingGeneration, !Task.isCancelled else { return }
            publicStatus.publish(snap)
            apply(.stateLoaded(snap, at: Self.nowMs()))
        } catch {
            apply(.stateFailed(JarvisError.wrap(error)))
            return
        }
        if case .team(let id)? = state.openChat {
            await loadDetail(id)
        }
    }

    private func loadDetail(_ id: String) async {
        guard let client else { return }
        if let d = try? await client.team(id) {
            apply(.detailLoaded(d, at: Self.nowMs()))
        }
    }

    private func apply(_ action: AppAction) {
        let effects = AppReducer.reduce(&state, action)
        for effect in effects {
            switch effect {
            case .markRead(let team):
                guard let client else { continue }
                Task { try? await client.action(client.api.read(team: team)) }
            case .fetchDetail(let team):
                Task { await self.loadDetail(team) }
            }
        }
    }

    // MARK: - Chats

    func open(_ chat: ChatID) { apply(.openChat(chat)) }
    func close(_ chat: ChatID) { apply(.closeChat(chat)) }

    func draft(_ chat: ChatID) -> String { drafts[chat] ?? "" }

    func send(_ chat: ChatID, text raw: String? = nil) async {
        let text = (raw ?? draft(chat)).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else {
            show("Skriv eller säg något först", error: true)
            return
        }
        guard let client else { return }
        let localID = UUID().uuidString
        if raw == nil { drafts[chat] = "" }
        apply(.sendStarted(chat, text: text, localID: localID, at: Self.nowMs()))
        sendCount += 1
        do {
            _ = try await client.action(client.api.say(text, to: chat))
            await refresh()
        } catch {
            apply(.sendFailed(chat, localID: localID))
            if raw == nil && draft(chat).isEmpty { drafts[chat] = text }
            show(JarvisError.wrap(error).message, error: true)
        }
    }

    func edit(_ chat: ChatID, line: ThreadLine, text: String) async -> Bool {
        guard line.isMine, !line.isPending, let id = line.messageID, let client else { return false }
        do {
            let reply = try await client.action(client.api.edit(chat, id: id, expected: line.text, text: text))
            guard reply.ok else { throw JarvisError.server(reply.message) }
            await refresh()
            return true
        } catch {
            show(JarvisError.wrap(error).message, error: true)
            return false
        }
    }

    func sendShared(_ draft: SharedDraft, message: String) async throws {
        guard let client else { throw JarvisError.unauthorized }
        let generation = pairingGeneration
        var files: [String]?
        if let name = draft.name {
            let path = try await client.upload(draft, name: name)
            guard generation == pairingGeneration else { throw JarvisError.unauthorized }
            files = [path]
        }
        let text = [message, draft.text].filter { !$0.isEmpty }.joined(separator: "\n")
        let reply = try await client.action(client.api.say(text, to: .jarvis, files: files))
        guard reply.ok else { throw JarvisError.server(reply.message) }
        if generation == pairingGeneration {
            ShortcutNavigation.shared.route.request()
            await refresh()
        }
    }

    func decide(_ permission: Permission, allow: Bool) async {
        guard let client else { return }
        apply(.decided(permissionID: permission.id))
        do {
            _ = try await client.action(client.api.decide(permission: permission.id, allow: allow))
            show(allow ? "Ja, tillåtet" : "Nej, nekat")
        } catch {
            show(JarvisError.wrap(error).message, error: true)
        }
        await refresh()
    }

    func retry(member: String) async {
        await run(okText: "Försöker igen") { c in try await c.action(c.api.retry(member: member)) }
    }

    func start(team: String) async {
        await run(okText: nil) { c in try await c.action(c.api.start(team: team)) }
    }

    private func run(okText: String?, _ work: (APIClient) async throws -> ActionReply) async {
        guard let client else { return }
        do {
            let reply = try await work(client)
            let text = okText ?? (reply.message.isEmpty ? "Klart" : reply.message)
            show(text)
        } catch {
            show(JarvisError.wrap(error).message, error: true)
        }
        await refresh()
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
        guard !isTranscribing else { return }
        do {
            try await recorder.start()
            isRecording = true
            recordingChat = chat
        } catch {
            show((error as? RecorderError)?.message ?? "Kunde inte starta mikrofonen.", error: true)
        }
    }

    func cancelRecording() {
        recorder.cancel()
        isRecording = false
        recordingChat = nil
    }

    private func finishRecording() async {
        let chat = recordingChat
        isRecording = false
        recordingChat = nil
        guard let chat, let client, let audio = recorder.stop() else { return }
        guard audio.seconds >= 0.5 else {
            show("Inspelningen blev för kort. Tryck, prata och tryck igen.", error: true)
            return
        }
        isTranscribing = true
        defer { isTranscribing = false }
        do {
            let wav = try WAV.canonical(audio.data)
            let reply = try await client.voice(wav: wav)
            let text = reply.text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else {
                show("Hörde inget. Prova igen lite närmare mikrofonen.", error: true)
                return
            }
            show("Du sa: \(text)")
            await send(chat, text: text)
        } catch is WAV.Problem {
            show("Ljudet gick inte att läsa. Prova igen.", error: true)
        } catch {
            show(JarvisError.wrap(error).message, error: true)
        }
    }

    // MARK: - Pairing

    /// Checks the address and key against the PC before saving them. Returns an error text.
    func pair(address: String, key: String) async -> String? {
        let pairing: Pairing
        switch Pairing.parse(address: address, key: key) {
        case .failure(let e): return e.message
        case .success(let p): pairing = p
        }
        let candidate = APIClient(pairing: pairing)
        do {
            _ = try await candidate.state()
        } catch {
            return JarvisError.wrap(error).message
        }
        do {
            try PairingStore.save(pairing)
        } catch {
            return "Kunde inte spara nyckeln i nyckelringen."
        }
        stopPolling()
        pairingGeneration = UUID()
        publicStatus.setEnabled(false)
        apply(.unpaired)
        self.pairing = pairing
        client = candidate
        startPolling()
        return nil
    }

    func unpair() {
        stopPolling()
        pairingGeneration = UUID()
        publicStatus.setEnabled(false)
        cancelRecording()
        PairingStore.clear()
        pairing = nil
        client = nil
        drafts = [:]
        apply(.unpaired)
    }

    // MARK: - Toasts

    func show(_ text: String, error: Bool = false) {
        toast = Toast(text: text, isError: error)
        UIAccessibility.post(notification: .announcement, argument: text)
    }
}
