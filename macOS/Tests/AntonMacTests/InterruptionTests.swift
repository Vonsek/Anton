import AppKit
import JarvisKit
import SwiftUI
import XCTest
@testable import AntonMac

private actor InterruptionHost: HostTransport {
    var needs: [String]
    init(_ needs: [String]) { self.needs = needs }

    private(set) var requests: [URLRequest] = []
    private var gate: CheckedContinuation<Void, Never>?
    private var delayed = false
    private var response = 200
    func present(_ next: [String]) { needs = next }
    func respond(with status: Int) { response = status }
    func holdNextRetry() { delayed = true }
    func release() { gate?.resume(); gate = nil }
    var waiting: Bool { gate != nil }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        if request.url?.path == "/api/retry" {
            requests.append(request)
            if delayed {
                delayed = false
                await withCheckedContinuation { gate = $0 }
            }
            return (response, Data(#"{"ok":true}"#.utf8))
        }
        if request.url?.path == "/api/team" {
            return (200, Data(#"{"id":"p","name":"Atlas","launched":true}"#.utf8))
        }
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
    func testRetryPinsTheErrorAndIgnoresDoubleTapAndDelayedSnapshot() async throws {
        let host = InterruptionHost([project, direct])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertEqual(model.chatsNeedingAttention, [.jarvis, .team("p")])
        let issue = try XCTUnwrap(model.directInterruption)
        model.draft.text = "A separate thought"
        await host.holdNextRetry()
        let first = Task { await model.retry(issue) }
        for _ in 0..<200 {
            if await host.waiting { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let waiting = await host.waiting
        await model.retry(issue)
        await host.release()
        await first.value
        XCTAssertTrue(waiting)
        await model.refresh()
        await model.retry(issue)
        let writes = await host.requests
        XCTAssertEqual(writes.count, 1)
        XCTAssertEqual(writes.first?.httpMethod, "POST")
        struct Retry: Decodable { let member: String; let at: Int64 }
        let body = try JSONDecoder().decode(Retry.self, from: XCTUnwrap(writes.first?.httpBody))
        XCTAssertEqual(body.member, "m")
        XCTAssertEqual(body.at, 1200)
        XCTAssertNil(model.directInterruption)
        XCTAssertEqual(model.chatsNeedingAttention, [.team("p")])
        XCTAssertEqual(model.draft.text, "A separate thought")
        XCTAssertEqual(model.lines.map(\.text), ["Check the draft"])
        await host.present([direct.replacingOccurrences(of: "1200", with: "1800")])
        await model.refresh()
        XCTAssertNotNil(model.directInterruption)
        await model.retry(issue)
        let requests = await host.requests
        XCTAssertEqual(requests.count, 1, "An old button must not retry a later failure")
    }

    @MainActor
    func testRetryRefusesOtherChatsRepairedHostsAndIncompleteErrors() async throws {
        let host = InterruptionHost([direct])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let issue = try XCTUnwrap(model.directInterruption)
        await model.open(.team("p"))
        XCTAssertNil(model.directInterruption)
        XCTAssertEqual(model.chatsNeedingAttention, [.jarvis])
        await model.retry(issue)
        model.disconnect()
        await model.pair(link.replacingOccurrences(of: "pc.", with: "other."))
        XCTAssertNotNil(model.directInterruption)
        await model.retry(issue)
        await host.present([#"{"kind":"fix","team":"home","member":"m"}"#,
                            #"{"kind":"fix","team":"home","member":" ","at":1200}"#])
        await model.refresh()
        XCTAssertNil(model.directInterruption)
        XCTAssertTrue(model.chatsNeedingAttention.isEmpty)
        let requests = await host.requests
        XCTAssertTrue(requests.isEmpty)
    }

    @MainActor
    func testApprovalTakesPriorityAndRejectedRetryCanBeTriedAgain() async throws {
        let approval = #"{"kind":"approve","perm":{"id":"decision","team":"home","tool":"test"}}"#
        let host = InterruptionHost([direct, approval])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertNil(model.directInterruption)
        XCTAssertEqual(model.approval?.id, "decision")
        await host.present([direct])
        await model.refresh()
        let issue = try XCTUnwrap(model.directInterruption)
        await host.respond(with: 500)
        await model.retry(issue)
        XCTAssertNotNil(model.alert)
        XCTAssertEqual(model.directInterruption, issue)
        await host.respond(with: 200)
        await model.retry(issue)
        XCTAssertNil(model.alert)
        XCTAssertNil(model.directInterruption)
        let requests = await host.requests
        XCTAssertEqual(requests.count, 2)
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
