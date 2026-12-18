import Foundation
import JarvisKit

/// Sends the requests built by `API` and turns the answers into models or `JarvisError`.
struct APIClient {
    let api: API
    private let session: URLSession

    init(pairing: Pairing) {
        api = API(pairing: pairing)
        let config = URLSessionConfiguration.ephemeral
        config.waitsForConnectivity = false
        config.timeoutIntervalForResource = 150
        config.httpShouldSetCookies = false
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        session = URLSession(configuration: config)
    }

    private func load(_ request: URLRequest) async throws -> (Int, Data) {
        let (data, response) = try await session.data(for: request)
        return ((response as? HTTPURLResponse)?.statusCode ?? 0, data)
    }

    private func decode<T: Decodable>(_ type: T.Type, _ request: URLRequest) async throws -> T {
        let (status, data) = try await load(request)
        return try Response.decode(T.self, status: status, body: data)
    }

    func state() async throws -> JarvisState {
        try await decode(JarvisState.self, api.state())
    }

    func team(_ id: String) async throws -> TeamDetail {
        try await decode(TeamDetail.self, api.team(id))
    }

    @discardableResult
    func action(_ request: URLRequest) async throws -> ActionReply {
        try await decode(ActionReply.self, request)
    }

    func upload(_ draft: SharedDraft, name: String) async throws -> String {
        struct Upload: Decodable { let ok: Bool; let path: String }
        let bytes = try Data(contentsOf: draft.file, options: .mappedIfSafe)
        let reply = try await decode(Upload.self, api.upload(bytes, named: name))
        guard reply.ok, !reply.path.isEmpty else { throw JarvisError.decoding }
        return reply.path
    }

    func voice(wav: Data) async throws -> VoiceReply {
        try await decode(VoiceReply.self, api.voice(wav: wav))
    }
}
