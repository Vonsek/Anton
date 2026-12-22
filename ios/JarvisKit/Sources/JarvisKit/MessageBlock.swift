import Foundation

/// The parts of a reply that need their own look. Bold text, code and links
/// inside a line stay as inline markdown.
public enum MessageBlock: Equatable, Sendable {
    case text(String)
    case heading(String)
    case code(String)

    // ponytail: no tables or nested quotes. They are shown as they were written.
    public static func parse(_ message: String) -> [MessageBlock] {
        var blocks = [MessageBlock]()
        var text = [String]()
        var code: [String]?
        func endText() {
            let whole = text.joined(separator: "\n").trimmingCharacters(in: .newlines)
            if !whole.trimmingCharacters(in: .whitespaces).isEmpty { blocks.append(.text(whole)) }
            text = []
        }
        for line in message.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).map(String.init) {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if let open = code {
                if trimmed == "```" {
                    blocks.append(.code(open.joined(separator: "\n")))
                    code = nil
                } else {
                    code = open + [line]
                }
            } else if trimmed.hasPrefix("```"), !trimmed.dropFirst(3).contains("`") {
                endText()
                code = []
            } else if let title = heading(trimmed) {
                endText()
                blocks.append(.heading(title))
            } else {
                text.append(bullet(line))
            }
        }
        endText()
        // A reply can end inside a code block.
        if let code { blocks.append(.code(code.joined(separator: "\n"))) }
        return blocks
    }

    private static func heading(_ line: String) -> String? {
        let marks = line.prefix { $0 == "#" }.count
        guard (1...6).contains(marks), line.dropFirst(marks).first == " " else { return nil }
        let title = line.dropFirst(marks).trimmingCharacters(in: .whitespaces)
        return title.isEmpty ? nil : title
    }

    private static func bullet(_ line: String) -> String {
        let indent = line.prefix { $0 == " " }
        let rest = line.dropFirst(indent.count)
        guard ["- ", "* ", "+ "].contains(where: { rest.hasPrefix($0) }) else { return line }
        return "\(indent)• \(rest.dropFirst(2))"
    }
}
