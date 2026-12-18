import Foundation

/// Where the PC is and the key it wants. The desktop shows both as one QR link:
/// `https://<pc>.<tailnet>.ts.net/?k=<key>`.
public struct Pairing: Equatable, Codable, Sendable {
    public var baseURL: URL
    public var key: String

    public init(baseURL: URL, key: String) {
        self.baseURL = baseURL
        self.key = key
    }

    /// A desktop companion accepts only the single secure pairing link
    /// generated in Windows settings. Do not silently drop extra parameters.
    public static func desktopLink(address: String) -> Result<Pairing, PairingError> {
        let link = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let parts = URLComponents(string: link),
              parts.scheme?.lowercased() == "https",
              let host = parts.host, !host.isEmpty,
              parts.user == nil, parts.password == nil, parts.fragment == nil,
              parts.path.isEmpty || parts.path == "/",
              let items = parts.queryItems, items.count == 1, items[0].name == "k",
              let value = items[0].value, isValidKey(value),
              !link.contains("\\")
        else { return .failure(.badAddress) }
        return parse(address: link)
    }

    /// Reads what the owner scanned, pasted or typed. A full link carries its own key;
    /// otherwise the key comes from the separate field.
    public static func parse(address rawAddress: String, key rawKey: String = "") -> Result<Pairing, PairingError> {
        var address = rawAddress.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !address.isEmpty else { return .failure(.missingAddress) }
        if !address.contains("://") {
            address = "\(defaultScheme(for: address))://\(address)"
        }
        guard var parts = URLComponents(string: address),
              let scheme = parts.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = parts.host, !host.isEmpty
        else { return .failure(.badAddress) }

        let linkKey = parts.queryItems?.first(where: { $0.name == "k" })?.value ?? ""
        let typedKey = rawKey.trimmingCharacters(in: .whitespacesAndNewlines)
        let key = linkKey.isEmpty ? typedKey : linkKey
        guard !key.isEmpty else { return .failure(.missingKey) }
        guard isValidKey(key) else { return .failure(.badKey) }

        parts.scheme = scheme
        parts.query = nil
        parts.fragment = nil
        parts.user = nil
        parts.password = nil
        while parts.path.hasSuffix("/") { parts.path.removeLast() }
        guard let url = parts.url else { return .failure(.badAddress) }
        return .success(Pairing(baseURL: url, key: key))
    }

    /// The desktop makes 64 hex characters; anything shorter than 20 it refuses anyway.
    public static func isValidKey(_ key: String) -> Bool {
        key.count >= 20 && key.count <= 256 && key.unicodeScalars.allSatisfy { ($0.isASCII && CharacterSet.alphanumerics.contains($0)) || $0 == "-" || $0 == "_" }
    }

    /// Tailscale names get HTTPS; a bare IP, `.local` or a single-word name on the LAN gets HTTP.
    static func defaultScheme(for address: String) -> String {
        let host = address.split(separator: "/").first.map(String.init) ?? address
        let name = host.split(separator: ":").first.map(String.init)?.lowercased() ?? host
        let isIPv4 = name.split(separator: ".").count == 4 && name.split(separator: ".").allSatisfy { UInt8($0) != nil }
        if isIPv4 || name.hasSuffix(".local") || !name.contains(".") { return "http" }
        return "https"
    }

    /// Shown in settings: the address without the scheme.
    public var displayAddress: String {
        var s = baseURL.absoluteString
        for p in ["https://", "http://"] where s.hasPrefix(p) { s.removeFirst(p.count) }
        return s
    }
}

public enum PairingError: Error, Equatable, Sendable {
    case missingAddress, badAddress, missingKey, badKey

    public var message: String {
        switch self {
        case .missingAddress: return "Skriv in datorns adress."
        case .badAddress: return "Adressen ser inte rätt ut. Den börjar oftast med https:// och slutar på .ts.net."
        case .missingKey: return "Nyckeln saknas. Skanna QR-koden eller skriv in nyckeln från datorn."
        case .badKey: return "Nyckeln ser inte rätt ut. Kopiera den igen från Anton på datorn."
        }
    }
}
