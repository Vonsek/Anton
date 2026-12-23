import Foundation

struct SharedDraft: Identifiable, Sendable {
    let directory: URL
    let name: String?
    let text: String
    var id: String { directory.lastPathComponent }
    var file: URL { directory.appendingPathComponent("payload") }
    private struct Info: Codable {
        let name: String?
        let text: String
    }

    private static var container: URL? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: "group.org.antonlocal.inbox")
    }

    static var available: Bool { container != nil }

    private static func root() throws -> URL {
        guard let group = container else {
            throw CocoaError(.fileNoSuchFile)
        }
        var inbox = group.appendingPathComponent("Inbox", isDirectory: true)
        try FileManager.default.createDirectory(at: inbox, withIntermediateDirectories: true,
            attributes: [.protectionKey: FileProtectionType.complete])
        var flags = URLResourceValues()
        flags.isExcludedFromBackup = true
        try inbox.setResourceValues(flags)
        return inbox
    }

    static func stage(file: URL?, name: String?, text: String) throws {
        let root = try root()
        let id = UUID().uuidString
        let staging = root.appendingPathComponent("." + id, isDirectory: true)
        let fm = FileManager.default
        try fm.createDirectory(at: staging, withIntermediateDirectories: false)
        do {
            if let file {
                let info = try file.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey])
                guard info.isRegularFile == true, info.isSymbolicLink != true,
                      let size = info.fileSize, size <= 50 * 1024 * 1024 else { throw CocoaError(.fileReadTooLarge) }
                let destination = staging.appendingPathComponent("payload")
                try fm.copyItem(at: file, to: destination)
                try fm.setAttributes([.protectionKey: FileProtectionType.complete], ofItemAtPath: destination.path)
            }
            let metadata = try JSONEncoder().encode(Info(name: name, text: text))
            try metadata.write(to: staging.appendingPathComponent("draft.json"), options: .completeFileProtection)
            try fm.moveItem(at: staging, to: root.appendingPathComponent(id))
        } catch {
            try fm.removeItem(at: staging)
            throw error
        }
    }

    /// A draft that cannot be read must not hide the others. It stays on disk, since
    /// a locked phone can also be the reason.
    static func pending() throws -> [SharedDraft] {
        let paths = try FileManager.default.contentsOfDirectory(at: root(), includingPropertiesForKeys: nil)
        return paths.filter { UUID(uuidString: $0.lastPathComponent) != nil }.compactMap { directory in
            guard let bytes = try? Data(contentsOf: directory.appendingPathComponent("draft.json")),
                  let info = try? JSONDecoder().decode(Info.self, from: bytes) else { return nil }
            return SharedDraft(directory: directory, name: info.name, text: info.text)
        }
    }

    func discard() throws { try FileManager.default.removeItem(at: directory) }
}
