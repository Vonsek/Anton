import AVFoundation
import JarvisKit
import Observation

/// Reads a new reply aloud while its conversation is open on screen.
@MainActor @Observable
final class ReplySpeaker {
    private static let key = "readReplies"
    private(set) var enabled = UserDefaults.standard.bool(forKey: ReplySpeaker.key)
    @ObservationIgnored private let voice = AVSpeechSynthesizer()
    @ObservationIgnored private var last: (chat: ChatID, id: String?)?

    init() {
        // Let iOS manage audio so the recorder keeps its own session.
        voice.usesApplicationAudioSession = false
    }

    func setEnabled(_ value: Bool) {
        enabled = value
        UserDefaults.standard.set(value, forKey: ReplySpeaker.key)
        if !value { stop() }
    }

    func stop() { voice.stopSpeaking(at: .immediate) }

    /// The reply that was there when the conversation opened is never read.
    func observe(_ reply: ThreadLine?, in chat: ChatID, language: String) {
        let before = last
        last = (chat, reply?.id)
        guard enabled, let before, before.chat == chat, let reply, reply.id != before.id else { return }
        let utterance = AVSpeechUtterance(string: String(MessageBlock.inline(reply.text).characters))
        let prefix = language.prefix(2)
        utterance.voice = AVSpeechSynthesisVoice.speechVoices().first { $0.language.hasPrefix(prefix) }
        voice.speak(utterance)
    }
}
