import CryptoKit
import Foundation
import JarvisKit
import Security

protocol HostTransport: Sendable {
    func load(_ request: URLRequest) async throws -> (Int, Data)
}

final class WindowsHost: NSObject, HostTransport, URLSessionTaskDelegate {
    private let session: URLSession

    override init() {
        let config = URLSessionConfiguration.ephemeral
        config.httpShouldSetCookies = false
        config.httpCookieStorage = nil
        config.urlCredentialStorage = nil
        config.urlCache = nil
        config.waitsForConnectivity = false
        config.timeoutIntervalForResource = 130
        session = URLSession(configuration: config)
        super.init()
    }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        guard request.url?.scheme == "https" else { throw JarvisError.unauthorized }
        let (bytes, response) = try await session.data(for: request, delegate: self)
        guard let http = response as? HTTPURLResponse else { throw JarvisError.decoding }
        return (http.statusCode, bytes)
    }

    // A redirect must never forward the pairing header to another URL.
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest,
                    completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

@MainActor
protocol LinkVault {
    var recoveryData: Data? { get }
    func saveRecovery(_ data: Data?)
    func read() throws -> Pairing?
    func save(_ link: Pairing) throws
    func clear() throws
    /// Unsent text by project or thread ID, with an empty ID for the main chat.
    var draftTexts: [String: String] { get }
    func saveDrafts(_ texts: [String: String])
    /// The computer that the drafts belong to, also when its key cannot be read.
    var savedAddress: URL? { get }
}

/// The Mac keeps drafts in memory only.
extension LinkVault {
    var draftTexts: [String: String] { [:] }
    func saveDrafts(_ texts: [String: String]) {}
    var savedAddress: URL? { nil }
}

/// Store the host and key together, so editing preferences cannot redirect a saved key.
struct MacKeychain: LinkVault {
    // This cache holds opaque retry markers only. The pairing remains in the Keychain.
    private static let recoveryKey = "org.antonlocal.mac.unconfirmed.v1"
    var recoveryData: Data? { UserDefaults.standard.data(forKey: Self.recoveryKey) }
    func saveRecovery(_ data: Data?) { UserDefaults.standard.set(data, forKey: Self.recoveryKey) }

    private struct Failure: Error { let code: OSStatus }
    private var query: [String: CFTypeRef] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: "org.antonlocal.mac" as CFString,
         kSecAttrAccount as String: "paired-windows-host" as CFString]
    }

    func read() throws -> Pairing? {
        var search = query
        search[kSecReturnData as String] = kCFBooleanTrue
        search[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        let status = SecItemCopyMatching(search as CFDictionary, &item)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let value = item as? Data else { throw Failure(code: status) }
        let link = try JSONDecoder().decode(Pairing.self, from: value)
        guard link.baseURL.scheme == "https", link.baseURL.host != nil,
              link.baseURL.user == nil, link.baseURL.password == nil, link.baseURL.query == nil,
              link.baseURL.fragment == nil, link.baseURL.path.isEmpty,
              Pairing.isValidKey(link.key) else { throw Failure(code: errSecDecode) }
        return link
    }

    func save(_ link: Pairing) throws {
        let payload = try JSONEncoder().encode(link)
        let changes: [String: CFTypeRef] = [
            kSecValueData as String: payload as CFData,
            kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        ]
        let result = SecItemUpdate(query as CFDictionary, changes as CFDictionary)
        if result == errSecSuccess { return }
        guard result == errSecItemNotFound else { throw Failure(code: result) }
        let insert = query.merging(changes) { _, value in value }
        let added = SecItemAdd(insert as CFDictionary, nil)
        guard added == errSecSuccess else { throw Failure(code: added) }
    }

    func clear() throws {
        let result = SecItemDelete(query as CFDictionary)
        guard result == errSecSuccess || result == errSecItemNotFound else { throw Failure(code: result) }
    }
}

struct Service: Sendable {
    let api: API
    let transport: HostTransport

    func decode<T: Decodable>(_ type: T.Type, _ request: URLRequest) async throws -> T {
        var request = request
        request.setValue(UserDefaults.standard.string(forKey: "language") ?? "en", forHTTPHeaderField: API.languageHeader)
        // The same request, and so the same ID, is sent again to a full queue.
        for pause in [500, 2_000] {
            let (status, data) = try await transport.load(request)
            guard Response.canRepeat(request, after: status) else {
                return try Response.decode(type, status: status, body: data)
            }
            try await Task.sleep(for: .milliseconds(pause))
        }
        let (status, data) = try await transport.load(request)
        return try Response.decode(type, status: status, body: data)
    }

    @discardableResult
    func action(_ request: URLRequest) async throws -> ActionReply {
        let result = try await decode(ActionReply.self, request)
        guard result.ok else { throw JarvisError.decoding }
        return result
    }

    func readUpload(_ file: URL) async throws -> UploadSource {
        let access = file.startAccessingSecurityScopedResource()
        defer { if access { file.stopAccessingSecurityScopedResource() } }
        let limit = 50 * 1024 * 1024
        let info = try file.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey])
        guard info.isRegularFile == true, let size = info.fileSize, size > 0, size <= limit
        else { throw FileProblem.invalid }
        let handle = try FileHandle(forReadingFrom: file)
        let bytes = try handle.read(upToCount: limit + 1)
        try handle.close()
        guard let bytes, bytes.count == size else { throw FileProblem.invalid }
        try Task.checkCancellation()
        return UploadSource(identity: .init(name: file.lastPathComponent, digest: Data(SHA256.hash(data: bytes))),
                            bytes: bytes)
    }

    func upload(_ file: UploadSource, to chat: ChatID, id: UUID) async throws -> (path: String, keyed: Bool) {
        struct Upload: Decodable {
            let ok: Bool
            let path: String
            let uploadId: String?
        }
        var request = api.upload(file.bytes, named: file.identity.name, to: chat)
        request.setValue(id.uuidString, forHTTPHeaderField: "X-Anton-Upload-ID")
        let result = try await decode(Upload.self, request)
        guard result.ok, !result.path.isEmpty, result.uploadId == nil || result.uploadId == id.uuidString
        else { throw JarvisError.decoding }
        return (result.path, result.uploadId != nil)
    }
}

struct UploadSource: Sendable {
    struct Identity: Equatable, Sendable {
        let name: String
        let digest: Data
    }
    let identity: Identity
    let bytes: Data
}

enum FileProblem: Error { case invalid }
