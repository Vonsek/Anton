import AVFoundation
import Foundation

enum RecorderError: Error {
    case denied
    case failed

    var message: String {
        switch self {
        case .denied: return "Anton får inte använda mikrofonen. Slå på det i Inställningar › Anton."
        case .failed: return "Kunde inte starta inspelningen."
        }
    }
}

/// Records 16 kHz mono 16-bit WAV, the format the PC's speech-to-text reads.
@MainActor
final class Recorder {
    struct Audio {
        let data: Data
        let seconds: Double
    }

    private var recorder: AVAudioRecorder?
    private var startedAt = Date()
    private let fileURL = FileManager.default.temporaryDirectory.appendingPathComponent("jarvis-rec.wav")

    func start() async throws {
        guard await AVAudioApplication.requestRecordPermission() else { throw RecorderError.denied }
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playAndRecord, mode: .default, options: [.defaultToSpeaker])
        try session.setActive(true)
        try? FileManager.default.removeItem(at: fileURL)
        let settings: [String: Any] = [
            AVFormatIDKey: Int(kAudioFormatLinearPCM),
            AVSampleRateKey: 16_000.0,
            AVNumberOfChannelsKey: 1,
            AVLinearPCMBitDepthKey: 16,
            AVLinearPCMIsFloatKey: false,
            AVLinearPCMIsBigEndianKey: false,
        ]
        let r = try AVAudioRecorder(url: fileURL, settings: settings)
        r.isMeteringEnabled = true
        guard r.record() else { throw RecorderError.failed }
        recorder = r
        startedAt = Date()
    }

    func level() -> Double {
        guard let recorder, recorder.isRecording else { return 0 }
        recorder.updateMeters()
        return min(1, pow(10, Double(recorder.averagePower(forChannel: 0)) / 30))
    }

    /// Stops and returns what was recorded; the file is removed right away.
    func stop() -> Audio? {
        guard let r = recorder else { return nil }
        r.stop()
        recorder = nil
        let seconds = Date().timeIntervalSince(startedAt)
        defer {
            try? FileManager.default.removeItem(at: fileURL)
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        }
        guard let data = try? Data(contentsOf: fileURL) else { return nil }
        return Audio(data: data, seconds: seconds)
    }

    func cancel() {
        recorder?.stop()
        recorder = nil
        try? FileManager.default.removeItem(at: fileURL)
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }
}
