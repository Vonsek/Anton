import AppKit
import JarvisKit
import SwiftUI
import XCTest
@testable import AntonMac

private actor InterruptionHost: HostTransport {
    var needs: [String]
    init(_ needs: [String]) { self.needs = needs }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        guard request.url?.path == "/api/state" else { return (404, Data()) }
        let state = """
        {"jarvis_team":"home","teams":[{"id":"home","jarvis":true,"name":"Anton","launched":true},
         {"id":"p","name":"Atlas","launched":true}],"needs":[\(needs.joined(separator: ","))],
         "jarvis":[{"id":"q","from":"user","text":"Check the draft","at":55}]}
        """
        return (200, Data(state.utf8))
    }
}

final class InterruptionTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)
    private let direct = #"{"kind":"fix","team":"home","team_name":"Internal","member":"m","member_name":"Reviewer","detail":"Internal failure","at":1200}"#
    private let project = #"{"kind":"fix","team":"p","team_name":"Atlas","member":"w","member_name":"Writer","detail":"Project failure","at":1400}"#

    @MainActor
    func testMainChatShowsItsOwnInterruptionWithoutProjectOrInternalDetails() async throws {
        let plain = try await render([])
        let repeated = try await render([])
        let unrelated = try await render([project])
        let interrupted = try await render([direct])
        let changed = direct.replacingOccurrences(of: "Internal", with: "Private")
            .replacingOccurrences(of: "Reviewer", with: "Planner")
        let combined = try await render([project, changed])
        XCTAssertTrue(plain == repeated, "The idle chat must render a stable frame")
        XCTAssertTrue(plain == unrelated, "A project interruption belongs in that project")
        XCTAssertTrue(plain != interrupted, "The main chat needs a way to retry interrupted work")
        XCTAssertTrue(interrupted == combined, "Team, role and diagnostic text must stay out of the main chat")
        if let folder = ProcessInfo.processInfo.environment["ANTON_SCREENSHOTS"] {
            let output = URL(fileURLWithPath: folder, isDirectory: true)
            try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            try interrupted.write(to: output.appendingPathComponent("interruption.png"), options: .atomic)
        }
    }

    @MainActor
    private func render(_ needs: [String]) async throws -> Data {
        _ = NSApplication.shared
        let model = Workspace(vault: MemoryVault(), transport: InterruptionHost(needs))
        await model.pair(link)
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertEqual(model.lines.map(\.text), ["Check the draft"])
        XCTAssertEqual(model.state.urgentNeeds.count, needs.count)
        let box = CGRect(x: 0, y: 0, width: 485, height: 360)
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
        return png
    }
}
