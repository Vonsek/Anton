import Foundation

/// A link between conversations, as the host writes it in an answer:
/// `[title](#conversation)` or `[title](#conversation/message)`.
public struct ChatLink: Hashable, Sendable {
    /// Only a text inside the app uses this address. It is not registered with the system.
    private static let scheme = "anton-chat"

    public let team: String
    public let message: String?
    public var isThread: Bool { team.hasPrefix("anton-direct-") }

    /// Reads the host's address or the app's own.
    public init?(_ url: URL) {
        guard url.scheme == Self.scheme || url.absoluteString.hasPrefix("#"),
              let address = url.fragment, address.utf8.count < 160 else { return nil }
        let parts = address.split(separator: "/", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
        guard let team = parts.first, parts.allSatisfy(Self.plain) else { return nil }
        // A heading on a web page is written the same way, such as #install. IDs of projects are 12 signs.
        let project = team.count == 12 && team.allSatisfy(\.isHexDigit)
        guard project || team == "anton-direct" || team.hasPrefix("anton-direct-") else { return nil }
        self.team = team
        message = parts.count > 1 ? parts[1] : nil
    }

    /// Every part was checked above, so this is always an address.
    public var url: URL {
        URL(string: "\(Self.scheme)://open#" + [team, message].compactMap { $0 }.joined(separator: "/"))!
    }

    /// An answer can hold any address behind a harmless title. Only web pages may leave the app.
    public static func isWebPage(_ url: URL) -> Bool {
        ["http", "https"].contains(url.scheme?.lowercased()) && url.host()?.isEmpty == false && url.user() == nil
    }

    private static func plain(_ part: String) -> Bool {
        !part.isEmpty && part.allSatisfy { $0 == "-" || ($0.isASCII && ($0.isLetter || $0.isNumber)) }
    }
}

extension MessageBlock {
    /// Bold text, code and links inside a line. A link to a conversation gets an
    /// address that the app opens itself, and is bold so that colour is not its only sign.
    /// Every other address than a web page is shown as plain text.
    public static func inline(_ text: String) -> AttributedString {
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        guard var shown = try? AttributedString(markdown: text, options: options) else { return AttributedString(text) }
        var links = [(range: Range<AttributedString.Index>, link: ChatLink?)]()
        for run in shown.runs {
            guard let url = run.link else { continue }
            let link = ChatLink(url)
            if link != nil || !ChatLink.isWebPage(url) { links.append((range: run.range, link: link)) }
        }
        for (range, link) in links {
            shown[range].link = link?.url
            guard link != nil else { continue }
            shown[range].inlinePresentationIntent = (shown[range].inlinePresentationIntent ?? []).union(.stronglyEmphasized)
        }
        return shown
    }

    /// The conversations an answer links to, with the title of each link.
    public static func links(in message: String) -> [(title: String, link: ChatLink)] {
        var found = [(title: String, link: ChatLink)]()
        for block in parse(message) {
            let shown: AttributedString
            switch block {
            case .text(let text), .heading(let text): shown = inline(text)
            case .code: continue
            }
            for (url, range) in shown.runs[\.link] {
                if let url, let link = ChatLink(url) {
                    found.append((title: String(shown[range].characters), link: link))
                }
            }
        }
        return found
    }
}
