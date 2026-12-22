import AppKit
import JarvisKit
import SwiftUI

/// An answer with its headings, lists and code. The owner's text stays as typed.
struct MessageBody: View {
    let text: String
    let mine: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 11) {
            if mine {
                Text(verbatim: text)
            } else {
                ForEach(Array(MessageBlock.parse(text).enumerated()), id: \.offset) { index, block in
                    switch block {
                    case .text(let text): Text(Self.inline(text))
                    case .heading(let title):
                        Text(Self.inline(title)).font(.system(size: 19, weight: .semibold)).accessibilityAddTraits(.isHeader)
                            .padding(.top, index == 0 ? 0 : 9)
                    case .code(let code): CodeBlock(code: code)
                    }
                }
            }
        }
        .font(.system(size: 16)).lineSpacing(5).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
    }

    static func inline(_ text: String) -> AttributedString {
        (try? AttributedString(markdown: text, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)))
            ?? AttributedString(text)
    }

    static func copy(_ text: String) -> Bool {
        NSPasteboard.general.clearContents()
        return NSPasteboard.general.setString(text, forType: .string)
    }
}

private struct CodeBlock: View {
    let code: String
    @Environment(\.words) private var words
    @Environment(\.colorScheme) private var scheme
    @State private var copied: Bool?

    var body: some View {
        let lines = Text(verbatim: code).font(.system(size: 14).monospaced()).lineSpacing(3)
            .fixedSize().padding(.vertical, 12).padding(.leading, 14)
        HStack(alignment: .top, spacing: 8) {
            ViewThatFits(in: .horizontal) {
                lines
                ScrollView(.horizontal) { lines }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button { copied = MessageBody.copy(code) } label: {
                Image(systemName: copied == nil ? "doc.on.doc" : copied == true ? "checkmark" : "xmark")
                    .frame(width: 28, height: 28).contentShape(Rectangle())
            }
            .buttonStyle(.plain).foregroundStyle(.secondary).padding(6)
            .help(words("Copy")).accessibilityLabel(words("Copy"))
        }
        .background(Palette(dark: scheme == .dark).raised, in: .rect(cornerRadius: 11))
        .overlay(RoundedRectangle(cornerRadius: 11).stroke(Palette(dark: scheme == .dark).line))
        // Code keeps its order when the app's language is written from the right.
        .environment(\.layoutDirection, .leftToRight)
        .task(id: copied) {
            guard copied != nil, (try? await Task.sleep(for: .seconds(1.6))) != nil else { return }
            copied = nil
        }
    }
}
