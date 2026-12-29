import AppKit
import JarvisKit
import SwiftUI
import XCTest
@testable import AntonMac

/// Emulate the Windows edit contract using strings only. No file is opened.
private actor AttachmentHost: HostTransport {
    private var message: String
    init(_ message: String) { self.message = message }
    private(set) var changes = [URLRequest]()

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        switch request.url?.path {
        case "/api/state":
            let body = String(decoding: try JSONEncoder().encode(message), as: UTF8.self)
            let json = """
            {"teams":[{"id":"home","jarvis":true}],"jarvis_team":"home",
             "jarvis":[{"id":"note","from":"user","to":"lead","text":\(body),"at":1750000000000}]}
            """
            return (200, Data(json.utf8))
        case "/api/edit":
            changes.append(request)
            struct Edit: Decodable { let expected: String; let text: String }
            let edit = try JSONDecoder().decode(Edit.self, from: request.httpBody ?? Data())
            func files(_ value: String) -> [Substring] {
                value.split(separator: "\n").filter { $0.hasPrefix("Bifogad fil:") }
            }
            guard edit.expected == message, files(edit.text) == files(message) else { return (409, Data()) }
            message = edit.text
            return (200, Data(#"{"ok":true}"#.utf8))
        default: return (404, Data())
        }
    }
}

final class AttachmentDisplayTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)
    private let files = """
    Bifogad fil: uploads/home/1750000000000-map.pdf
    Bifogad fil: uploads\\home\\mobile-0123456789abcdef0123456789abcdef-flight notes.txt
    """

    @MainActor
    func testCaptionEditRoundTripsTheExactOriginalAttachmentLines() async throws {
        let original = "Review these\n" + files
        let host = AttachmentHost(original)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let line = try XCTUnwrap(model.lines.first)
        model.draft.reply = line
        XCTAssertTrue(model.draft.message.hasPrefix("> Review these map.pdf flight notes.txt"))
        XCTAssertFalse(model.draft.message.contains("uploads"))
        model.draft = Draft(text: "Unrelated draft")
        model.edit(line)
        XCTAssertEqual(model.draft.text, "Review these")
        model.draft.text = "Updated caption"
        await model.send()
        XCTAssertNil(model.alert)
        XCTAssertEqual(model.lines.first?.text, "Updated caption\n" + files)
        XCTAssertEqual(model.draft.text, "Unrelated draft")
        let writes = await host.changes
        XCTAssertEqual(writes.count, 1)
        let body = try JSONDecoder().decode([String: String].self, from: XCTUnwrap(writes.first?.httpBody))
        XCTAssertEqual(body, ["id": "note", "team": "jarvis", "expected": original, "text": "Updated caption\n" + files])
    }

    @MainActor
    func testRemovingThenAddingACaptionKeepsTheOriginalFiles() async throws {
        let host = AttachmentHost("Review these\n" + files)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        model.edit(try XCTUnwrap(model.lines.first))
        model.draft.text = ""
        XCTAssertTrue(model.canSend)
        await model.send()
        XCTAssertNil(model.alert)
        let fileOnly = try XCTUnwrap(model.lines.first)
        XCTAssertEqual(fileOnly.text, files)
        XCTAssertEqual(Draft(text: "Thanks", reply: fileOnly).message, "> map.pdf flight notes.txt\n\nThanks")
        model.edit(fileOnly)
        XCTAssertEqual(model.draft.text, "")
        model.draft.text = "Review approved"
        await model.send()
        XCTAssertNil(model.alert)
        XCTAssertEqual(model.lines.first?.text, "Review approved\n" + files)
        let writes = await host.changes
        XCTAssertEqual(writes.count, 2)
    }

    @MainActor
    func testExamplesInAssistantTextAndTheCaptionArePreserved() async throws {
        let literal = "Bifogad fil: project notes"
        let original = literal + "\n" + files
        let model = Workspace(vault: MemoryVault(), transport: AttachmentHost(original))
        await model.pair(link)
        var line = try XCTUnwrap(model.lines.first)
        let content = MessageContent(line)
        XCTAssertEqual(content.caption, literal)
        XCTAssertEqual(content.visibleText, "\(literal)\nmap.pdf\nflight notes.txt")
        XCTAssertEqual(content.replacingCaption(literal), original)
        line.isMine = false
        XCTAssertEqual(MessageContent(line).visibleText, original)
        XCTAssertTrue(MessageContent(line).filenames.isEmpty)
    }

    @MainActor
    func testOrdinaryMarkerLikeTextStaysInTheEditor() async throws {
        for literal in [
            "Bifogad fil: project notes",
            "Bifogad fil: uploads/home/notes.txt",
            "Bifogad fil: uploads/home/mobile-not-a-receipt-notes.txt",
            "Bifogad fil: uploads/home/mobile-0123456789abcdef0123456789abcdeg-name.txt",
            "Bifogad fil: uploads/home/1750000000000-",
            "Bifogad fil: see uploads/home/1750000000000-map.pdf",
            "Bifogad fil: uploads/other team/1750000000000-map.pdf",
            "Example\n\(files)\nEnd of example",
            "Example Bifogad fil: uploads/home/1750000000000-map.pdf"
        ] {
            let model = Workspace(vault: MemoryVault(), transport: AttachmentHost(literal))
            await model.pair(link)
            model.edit(try XCTUnwrap(model.lines.first))
            XCTAssertEqual(model.draft.text, literal)
            XCTAssertEqual(model.draft.message, literal)
        }
    }

    @MainActor
    func testChatShowsOriginalFilenamesWithoutTheirStorageIdentifiers() async throws {
        let baseline = try await render(files)
        let repeated = try await render(files)
        let relocated = files.replacingOccurrences(of: "1750000000000", with: "1799999999999")
            .replacingOccurrences(of: "0123456789abcdef", with: "abcdef0123456789")
        let moved = try await render(relocated)
        let renamed = try await render(files.replacingOccurrences(of: "map.pdf", with: "route.pdf"))
        XCTAssertTrue(baseline == repeated)
        XCTAssertTrue(baseline == moved, "Storage identifiers must not change the owner-facing attachment")
        XCTAssertTrue(baseline != renamed, "The original filename must remain visible")
        if let folder = ProcessInfo.processInfo.environment["ANTON_SCREENSHOTS"] {
            let output = URL(fileURLWithPath: folder, isDirectory: true)
            try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            try baseline.write(to: output.appendingPathComponent("attachments.png"), options: .atomic)
        }
    }

    @MainActor
    private func render(_ suffix: String) async throws -> Data {
        _ = NSApplication.shared
        let host = AttachmentHost("Review these\n" + suffix)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertEqual(model.lines.count, 1)
        let box = CGRect(x: 0, y: 0, width: 485, height: 380)
        let chat = Conversation(model: model)
            .environment(\.words, Words("en"))
            .environment(\.colorScheme, .dark)
            .frame(width: box.width, height: box.height)
            .background(Palette(dark: true).surface)
        let root = NSHostingView(rootView: chat)
        let window = NSWindow(contentRect: box, styleMask: .borderless, backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: .darkAqua)
        window.contentView = root
        defer { window.contentView = nil }
        root.frame = box
        root.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(200))
        root.layoutSubtreeIfNeeded()
        root.displayIfNeeded()
        let bitmap = try XCTUnwrap(root.bitmapImageRepForCachingDisplay(in: box))
        root.cacheDisplay(in: box, to: bitmap)
        let png = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        XCTAssertGreaterThan(png.count, 3_000)
        let writes = await host.changes
        XCTAssertTrue(writes.isEmpty)
        return png
    }
}
