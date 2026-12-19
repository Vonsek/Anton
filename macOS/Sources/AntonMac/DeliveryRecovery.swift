import CryptoKit
import Foundation
import JarvisKit

/// Keep a lost acknowledgement recoverable without retaining the message.
/// Only send() consults this record, never opening a window or reconnecting.
struct DeliveryRecovery {
    private struct Marker: Codable {
        let id: UUID
        let scope: Data
        let fingerprint: Data
    }

    let id: UUID
    let retry: Bool
    let pending: Data?
    let confirmed: Data?

    init(saved: Data?, pairing: Pairing, chat: ChatID, text: String?, inMemoryID: UUID?) throws {
        let encoder = JSONEncoder()
        let key = SymmetricKey(data: Data(pairing.key.utf8))
        let target = [pairing.baseURL.absoluteString] + (chat.teamID.map { ["project", $0] } ?? ["main"])
        func signature(_ fields: [String]) throws -> Data {
            let bytes = try encoder.encode(fields)
            return Data(HMAC<SHA256>.authenticationCode(for: bytes, using: key))
        }
        let scope = try signature(["anton.delivery.scope.v1"] + target)
        var entries = try saved.map { try JSONDecoder().decode([Marker].self, from: $0) } ?? []
        let prior = entries.first { $0.scope == scope }
        entries.removeAll { $0.scope == scope }
        confirmed = entries.isEmpty ? nil : try encoder.encode(entries)

        // Windows allocates upload paths. Until it can replay an upload by
        // identity, a matching caption cannot establish that files are equal.
        guard let text else {
            id = inMemoryID ?? UUID()
            retry = inMemoryID != nil
            pending = confirmed
            return
        }

        func fingerprint(_ id: UUID) throws -> Data {
            try signature(["anton.delivery.text.v1", id.uuidString] + target + [text])
        }
        var previous = inMemoryID
        if previous == nil, let prior, try fingerprint(prior.id) == prior.fingerprint {
            previous = prior.id
        }
        let chosen = previous ?? UUID()
        id = chosen
        retry = previous != nil
        entries.append(Marker(id: chosen, scope: scope, fingerprint: try fingerprint(chosen)))
        pending = try encoder.encode(entries)
    }
}
