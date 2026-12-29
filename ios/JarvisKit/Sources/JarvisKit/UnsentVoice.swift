import Foundation

/// A recording that its computer has not written down yet.
public struct UnsentVoice: Identifiable, Sendable {
    public let chat: ChatID
    public let computer: URL
    fileprivate let file: URL
    /// Only when the file could not be written.
    fileprivate let audio: Data?
    public var id: String { file.lastPathComponent }

    public func wav() throws -> Data { try audio ?? Data(contentsOf: file) }
}

/// Keeps recordings on this device until their computer has answered, so they survive a restart.
/// Every computer has its own folder, because a recording must never reach another one.
public struct VoiceShelf: Sendable {
    private let root: URL

    public init(_ root: URL) { self.root = root }

    /// The name alone says where a recording belongs. A locked phone can list files but not read them.
    public func keep(_ wav: Data, in chat: ChatID, for computer: URL) -> UnsentVoice {
        let folder = folder(for: computer)
        let time = String(Int64(Date().timeIntervalSince1970 * 1000))
        let file = folder.appendingPathComponent([time, UUID().uuidString, Self.plain(chat.teamID ?? "")].joined(separator: "_"))
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            var root = root, flags = URLResourceValues()
            flags.isExcludedFromBackup = true
            try root.setResourceValues(flags)
            try wav.write(to: file, options: [.atomic, .completeFileProtection])
            return UnsentVoice(chat: chat, computer: computer, file: file, audio: nil)
        } catch {
            return UnsentVoice(chat: chat, computer: computer, file: file, audio: wav)
        }
    }

    /// The recordings that wait for this computer, oldest first.
    public func waiting(for computer: URL) -> [UnsentVoice] {
        let folder = folder(for: computer)
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
        return names.sorted().compactMap { name in
            let parts = name.split(separator: "_", omittingEmptySubsequences: false).map(String.init)
            guard parts.count == 3, UUID(uuidString: parts[1]) != nil, let team = parts[2].removingPercentEncoding else { return nil }
            return UnsentVoice(chat: team.isEmpty ? .jarvis : .team(team), computer: computer,
                               file: folder.appendingPathComponent(name), audio: nil)
        }
    }

    public func remove(_ voice: UnsentVoice) { try? FileManager.default.removeItem(at: voice.file) }
    public func removeAll() { try? FileManager.default.removeItem(at: root) }

    private func folder(for computer: URL) -> URL {
        root.appendingPathComponent(Self.plain(computer.absoluteString), isDirectory: true)
    }

    private static func plain(_ text: String) -> String {
        text.addingPercentEncoding(withAllowedCharacters: CharacterSet(charactersIn: "-").union(.alphanumerics)) ?? ""
    }
}
