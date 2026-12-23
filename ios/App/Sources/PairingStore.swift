import Foundation
import Security
import JarvisKit

/// The key lives in the Keychain (this device only); the address is not secret and lives in
/// UserDefaults.
enum PairingStore {
    private static let service = "org.antonlocal.app.pairing"
    private static let account = "desktop-key"
    private static let addressKey = "pairing.baseURL"

    static var address: URL? { UserDefaults.standard.string(forKey: addressKey).flatMap { URL(string: $0) } }

    /// Only a missing key means that the phone is not paired. After any other failure
    /// a new pairing would replace the saved drafts.
    static func load() throws -> Pairing? {
        guard let url = address, let key = try readKey()
        else { return nil }
        return Pairing(baseURL: url, key: key)
    }

    static func save(_ pairing: Pairing) throws {
        try writeKey(pairing.key)
        UserDefaults.standard.set(pairing.baseURL.absoluteString, forKey: addressKey)
    }

    static func clear() {
        SecItemDelete(baseQuery() as CFDictionary)
        UserDefaults.standard.removeObject(forKey: addressKey)
    }

    private static func baseQuery() -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
    }

    private static func readKey() throws -> String? {
        var query = baseQuery()
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = item as? Data else { throw KeychainError(status: status) }
        return String(data: data, encoding: .utf8)
    }

    struct KeychainError: Error { let status: OSStatus }

    private static func writeKey(_ key: String) throws {
        let data = Data(key.utf8)
        let update: [String: Any] = [
            kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let status = SecItemUpdate(baseQuery() as CFDictionary, update as CFDictionary)
        if status == errSecSuccess { return }
        guard status == errSecItemNotFound else { throw KeychainError(status: status) }
        var add = baseQuery()
        add.merge(update) { _, new in new }
        let added = SecItemAdd(add as CFDictionary, nil)
        guard added == errSecSuccess else { throw KeychainError(status: added) }
    }
}

/// The same storage contract as the Mac app. The key stays readable while the
/// phone is locked so that a background check can ask what needs the owner.
struct PhoneVault: LinkVault {
    // Opaque retry markers only. The key never leaves the Keychain.
    private static let recoveryKey = "delivery.unconfirmed.v1"
    var recoveryData: Data? { UserDefaults.standard.data(forKey: Self.recoveryKey) }
    func saveRecovery(_ data: Data?) { UserDefaults.standard.set(data, forKey: Self.recoveryKey) }
    // Unsent text survives an update or a renewed signature, but not a disconnect.
    private static let draftKey = "drafts.v1"
    var draftTexts: [String: String] { UserDefaults.standard.dictionary(forKey: Self.draftKey) as? [String: String] ?? [:] }
    func saveDrafts(_ texts: [String: String]) {
        UserDefaults.standard.set(texts.isEmpty ? nil : texts, forKey: Self.draftKey)
    }
    var savedAddress: URL? { PairingStore.address }
    func read() throws -> Pairing? { try PairingStore.load() }
    func save(_ link: Pairing) throws { try PairingStore.save(link) }
    func clear() throws { PairingStore.clear() }
}
