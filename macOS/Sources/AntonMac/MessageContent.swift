import Foundation
import JarvisKit

/// Windows appends one immutable upload reference per file to owner messages.
/// Only recognize a trailing block of host-generated names. Never open a path
/// supplied by the transcript, or rewrite the raw message used for edit checks.
struct MessageContent {
    let caption: String
    let filenames: [String]
    private let references: String

    private static let marker = "Bifogad fil: "

    init(_ line: ThreadLine) {
        self.init(text: line.text, fromOwner: line.isMine)
    }

    init(text: String, fromOwner: Bool) {
        guard fromOwner, text.contains(Self.marker) else {
            caption = text
            filenames = []
            references = ""
            return
        }

        var body = text[...]
        var start = body.endIndex
        var names: [String] = []
        while !body.isEmpty {
            let separator = body.lastIndex { $0 == "\n" || $0 == "\r\n" }
            let tail = separator.map { body.index(after: $0) } ?? body.startIndex
            guard let name = Self.filename(in: body[tail...]) else { break }
            names.append(name)
            start = tail
            body = body[..<(separator ?? body.startIndex)]
        }
        caption = String(body)
        filenames = Array(names.reversed())
        references = String(text[start...])
    }

    var visibleText: String {
        ([caption] + filenames).filter { !$0.isEmpty }.joined(separator: "\n")
    }

    /// List previews arrive on one line and can end halfway through a path.
    static func preview(_ text: String) -> String {
        let whole = text.replacingOccurrences(
            of: #"(^| )Bifogad fil: ([A-Za-z]:[\\/]|[\\/]|uploads[\\/]).*…$"#, with: "…", options: .regularExpression
        )
        let content = MessageContent(
            text: whole.replacingOccurrences(of: " " + marker, with: "\n" + marker), fromOwner: true
        )
        return Present.oneLine(content.filenames.isEmpty ? whole : content.visibleText)
    }

    func replacingCaption(_ text: String) -> String {
        [text, references].filter { !$0.isEmpty }.joined(separator: "\n")
    }

    private static func filename(in line: Substring) -> String? {
        guard line.hasPrefix(marker) else { return nil }
        let path = String(line.dropFirst(marker.count)).replacingOccurrences(of: "\\", with: "/")
        let parts = path.split(separator: "/", omittingEmptySubsequences: false)
        guard parts.count >= 3, parts[parts.count - 3] == "uploads",
              parts.count == 3 || path.hasPrefix("/") ||
                (path.first?.isLetter == true && path.dropFirst().hasPrefix(":/")) else { return nil }
        let team = parts[parts.count - 2]
        guard !team.isEmpty, team.allSatisfy({
            $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_")
        }) else { return nil }

        let stored = parts[parts.count - 1]
        let mobile = stored.hasPrefix("mobile-")
        let fields = stored.dropFirst(mobile ? 7 : 0).split(separator: "-", maxSplits: 1, omittingEmptySubsequences: false)
        guard fields.count == 2, !fields[1].isEmpty,
              fields[0].count == (mobile ? 32 : 13),
              fields[0].allSatisfy({ $0.isASCII && (mobile ? $0.isHexDigit : $0.isNumber) }) else { return nil }
        return String(fields[1])
    }
}
