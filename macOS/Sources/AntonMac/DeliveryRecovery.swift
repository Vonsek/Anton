import CryptoKit
import Foundation
import JarvisKit

/// Keep a lost acknowledgement recoverable without retaining the message.
/// Only send() consults this record, never opening a window or reconnecting.
struct DeliveryRecovery {
    enum Operation {
        case message
        case upload(UploadSource.Identity)
        case attachment(UUID)
    }

    private struct Marker: Codable {
        let id: UUID
        let scope: Data
        let fingerprint: Data
    }

    let id: UUID
    let retry: Bool
    let pending: Data?
    let confirmed: Data?
    /// The saved record when the owner has given up on this chat's message. The file can still be reused.
    let withoutMessage: Data?

    init(saved: Data?, pairing: Pairing, chat: ChatID, text: String?, inMemoryID: UUID?,
         operation: Operation = .message) throws {
        let encoder = JSONEncoder()
        let key = SymmetricKey(data: Data(pairing.key.utf8))
        let target = [pairing.baseURL.absoluteString] + (chat.teamID.map { ["project", $0] } ?? ["main"])
        func signature(_ fields: [String]) throws -> Data {
            let bytes = try encoder.encode(fields)
            return Data(HMAC<SHA256>.authenticationCode(for: bytes, using: key))
        }
        let messageScope = try signature(["anton.delivery.scope.v1"] + target)
        let uploadScope = try signature(["anton.upload.scope.v1"] + target)
        let scope: Data
        let payload: [String]?
        let namespace: String
        switch operation {
        case .message:
            scope = messageScope
            payload = text.map { [$0] }
            namespace = "anton.delivery.text.v1"
        case .attachment(let uploadID):
            scope = messageScope
            payload = text.map { [$0, uploadID.uuidString] }
            namespace = "anton.delivery.attachment.v1"
        case .upload(let file):
            scope = uploadScope
            payload = [file.name, file.digest.base64EncodedString()]
            namespace = "anton.upload.file.v1"
        }

        var entries = try saved.map { try JSONDecoder().decode([Marker].self, from: $0) } ?? []
        let others = entries.filter { $0.scope != messageScope }
        withoutMessage = others.isEmpty ? nil : try encoder.encode(others)
        let prior = entries.first { $0.scope == scope }
        entries.removeAll { $0.scope == scope }
        // Keep both markers through an interrupted send. Acknowledging the
        // message retires this chat's upload and message together.
        let remaining = entries.filter { $0.scope != uploadScope && $0.scope != messageScope }
        confirmed = remaining.isEmpty ? nil : try encoder.encode(remaining)
        if case .message = operation { entries = remaining }

        // Older hosts do not echo the upload ID. Never treat a matching
        // caption as proof that a file selected after restart is the same.
        guard let payload else {
            id = inMemoryID ?? UUID()
            retry = inMemoryID != nil
            pending = confirmed
            return
        }

        func fingerprint(_ id: UUID) throws -> Data {
            try signature([namespace, id.uuidString] + target + payload)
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
