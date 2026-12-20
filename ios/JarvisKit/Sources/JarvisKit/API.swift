import Foundation

/// A chat in the app: the one with Jarvis, or the one with a team's lead.
public enum ChatID: Hashable, Sendable {
    case jarvis
    case team(String)

    public var teamID: String? {
        if case .team(let id) = self { return id }
        return nil
    }
}

/// A single pending navigation survives a cold start or the pairing screen.
public struct AssistantShortcut: Sendable {
    public private(set) var pending = false
    public init() {}
    public mutating func request() { pending = true }

    public mutating func consume(into path: inout [ChatID]) -> Bool {
        guard pending else { return false }
        pending = false
        path = [.jarvis]
        return true
    }
}

/// Builds the requests the desktop understands (see mobile.rs). Every request carries the
/// key in `X-Jarvis-Key`; nothing is ever put in the URL.
public struct API: Sendable {
    public let pairing: Pairing

    public init(pairing: Pairing) {
        self.pairing = pairing
    }

    public static let keyHeader = "X-Jarvis-Key"

    public func state() -> URLRequest {
        get("api/state")
    }

    public func team(_ id: String) -> URLRequest {
        get("api/team", query: "id=\(Self.encode(id))")
    }

    public func search(_ phrase: String) -> URLRequest {
        get("api/search", query: "q=\(Self.encode(phrase))")
    }

    public func history(team: String, until: String) -> URLRequest {
        get("api/history", query: "team=\(Self.encode(team))&until=\(Self.encode(until))")
    }

    /// Reuse a delivery ID when retrying the same draft after a lost response.
    /// Two new messages with identical text are still independent requests.
    public func say(
        _ text: String, to chat: ChatID, files: [String]? = nil, deliveryID: UUID = UUID()
    ) -> URLRequest {
        let body = SayBody(text: text, team: chat.teamID, to: chat.teamID == nil ? nil : "lead", files: files)
        var request = post("api/say", body)
        request.setValue(deliveryID.uuidString, forHTTPHeaderField: "Idempotency-Key")
        return request
    }

    public func edit(_ chat: ChatID, id: String, expected: String, text: String) -> URLRequest {
        let team: String
        switch chat {
        case .jarvis: team = "jarvis"
        case .team(let key): team = key
        }
        return post("api/edit", ["team": team, "id": id, "expected": expected, "text": text])
    }

    public func upload(_ bytes: Data, named name: String, to chat: ChatID = .jarvis) -> URLRequest {
        let scope = chat.teamID.map { "team=\(Self.encode($0))&" } ?? ""
        var r = request("api/upload", query: scope + "name=\(Self.encode(name))", timeout: 120)
        r.httpMethod = "POST"
        r.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        r.httpBody = bytes
        return r
    }

    public func read(team: String, through: String? = nil) -> URLRequest {
        post("api/read", ReadBody(team: team, through: through))
    }

    public func decide(permission id: String, allow: Bool) -> URLRequest {
        post("api/decide", DecideBody(id: id, allow: allow))
    }

    public func interrupt(member: String) -> URLRequest {
        post("api/interrupt", MemberBody(member: member))
    }

    public func retry(member: MemberInfo) -> URLRequest {
        retry(member: member.id, at: member.at)
    }

    public func retry(member: String, at: Int64? = nil) -> URLRequest {
        post("api/retry", RetryBody(member: member, at: at))
    }

    public func setResourceMode(_ mode: HostResources.Mode) -> URLRequest {
        post("api/resource-mode", ["mode": mode.rawValue])
    }

    public func setHeavyWorkPaused(_ paused: Bool) -> URLRequest {
        post(paused ? "api/pause-heavy" : "api/resume-heavy", [String: String]())
    }

    public func start(team: String) -> URLRequest {
        post("api/start", TeamBody(team: team))
    }

    /// A 16 kHz mono WAV; the PC turns it into text. That can take a while on first use.
    public func voice(wav: Data) -> URLRequest {
        var r = request("api/voice", query: nil, timeout: 120)
        r.httpMethod = "POST"
        r.setValue("audio/wav", forHTTPHeaderField: "Content-Type")
        r.httpBody = wav
        return r
    }

    // MARK: - Building

    struct SayBody: Encodable { let text: String; let team: String?; let to: String?; let files: [String]? }
    struct TeamBody: Encodable { let team: String }
    struct ReadBody: Encodable { let team: String; let through: String? }
    struct DecideBody: Encodable { let id: String; let allow: Bool }
    struct MemberBody: Encodable { let member: String }
    struct RetryBody: Encodable { let member: String; let at: Int64? }

    func url(_ path: String, query: String?) -> URL {
        var parts = URLComponents(url: pairing.baseURL, resolvingAgainstBaseURL: false) ?? URLComponents()
        let base = parts.path.hasSuffix("/") ? String(parts.path.dropLast()) : parts.path
        parts.path = base + "/" + path
        parts.percentEncodedQuery = query
        return parts.url ?? pairing.baseURL
    }

    func request(_ path: String, query: String?, timeout: TimeInterval) -> URLRequest {
        var r = URLRequest(url: url(path, query: query), cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: timeout)
        r.setValue(pairing.key, forHTTPHeaderField: Self.keyHeader)
        r.setValue("application/json", forHTTPHeaderField: "Accept")
        return r
    }

    func get(_ path: String, query: String? = nil) -> URLRequest {
        request(path, query: query, timeout: 12)
    }

    func post<T: Encodable>(_ path: String, _ body: T) -> URLRequest {
        var r = request(path, query: nil, timeout: 20)
        r.httpMethod = "POST"
        r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        r.httpBody = try? JarvisJSON.encoder.encode(body)
        return r
    }

    /// The desktop does not decode `%xx`, so only plain characters pass through untouched.
    static func encode(_ value: String) -> String {
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
        return value.addingPercentEncoding(withAllowedCharacters: allowed) ?? value
    }
}

/// What went wrong, in words the owner understands.
public enum JarvisError: Error, Equatable, Sendable {
    /// 401: the key is wrong or was renewed on the PC.
    case unauthorized
    /// 403: the phone app is switched off in Jarvis on the PC.
    case switchedOff(String)
    /// The PC answered with `{"error": "…"}`.
    case server(String)
    case badStatus(Int)
    case decoding
    /// No answer at all: the PC is asleep, Jarvis is closed or Tailscale is off.
    case offline(String)

    public var message: String {
        switch self {
        case .unauthorized: return "Nyckeln stämmer inte längre. Koppla telefonen igen med QR-koden på datorn."
        case .switchedOff(let text): return text.isEmpty ? "Mobilappen är avstängd i Anton på datorn." : text
        case .server(let text): return text
        case .badStatus(let code): return "Datorn svarade med fel \(code)."
        case .decoding: return "Datorn svarade med något appen inte förstår. Uppdatera Anton på datorn."
        case .offline(let text): return text
        }
    }

    /// The key no longer works: polling more will not help.
    public var needsPairing: Bool { self == .unauthorized }

    public static func wrap(_ error: Error) -> JarvisError {
        if let e = error as? JarvisError { return e }
        if error is DecodingError { return .decoding }
        if let u = error as? URLError {
            switch u.code {
            case .timedOut: return .offline("Datorn svarar inte. Är den vaken och är Anton igång?")
            case .notConnectedToInternet, .networkConnectionLost, .dataNotAllowed:
                return .offline("Telefonen är inte uppkopplad.")
            case .cannotFindHost, .dnsLookupFailed:
                return .offline("Hittar inte datorn. Är Tailscale igång i telefonen?")
            case .cannotConnectToHost:
                return .offline("Når inte Anton på datorn. Är Anton igång?")
            case .secureConnectionFailed, .serverCertificateUntrusted, .serverCertificateHasBadDate,
                 .serverCertificateNotYetValid, .serverCertificateHasUnknownRoot, .appTransportSecurityRequiresSecureConnection:
                return .offline("Säker anslutning misslyckades. Använd https-adressen från Tailscale.")
            case .cancelled: return .offline("Avbrutet.")
            default: return .offline("Når inte datorn.")
            }
        }
        return .offline("Når inte datorn.")
    }
}

/// Turns a raw HTTP answer into data or a `JarvisError`.
public enum Response {
    public static func check(status: Int, body: Data) throws -> Data {
        switch status {
        case 200..<300:
            return body
        case 401:
            throw JarvisError.unauthorized
        case 403:
            let text = String(data: body, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            throw JarvisError.switchedOff(text.hasPrefix("<") ? "" : text)
        default:
            if let obj = try? JSONSerialization.jsonObject(with: body) as? [String: Any],
               let text = obj["error"] as? String, !text.isEmpty {
                throw JarvisError.server(text)
            }
            throw JarvisError.badStatus(status)
        }
    }

    public static func decode<T: Decodable>(_ type: T.Type, status: Int, body: Data) throws -> T {
        let data = try check(status: status, body: body)
        do {
            return try JarvisJSON.decoder.decode(T.self, from: data)
        } catch {
            throw JarvisError.decoding
        }
    }
}
