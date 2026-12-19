import AppKit
import JarvisKit
import SwiftUI
import XCTest
@testable import AntonMac

private struct RoadmapHost: HostTransport {
    let project: String

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        switch request.url?.path {
        case "/api/state":
            return (200, Data(#"{"jarvis_team":"home","teams":[{"id":"home","jarvis":true},{"id":"p","name":"Atlas","launched":true}],"jarvis":[]}"#.utf8))
        case "/api/team":
            return (200, Data(project.utf8))
        default: throw JarvisError.decoding
        }
    }
}

final class RoadmapTests: XCTestCase {
    // All eight linked tasks belong to the goal. The local board and the
    // short activity feed intentionally have different sizes.
    private let project = """
    {"id":"p","name":"Atlas","launched":true,"roadmap_error":false,
     "goal":{"total":192,"done":181,"working":4,"planned":5,"review":2,"percent":94},
     "tasks":[{"n":3,"title":"Review","status":"review","who":"QA"}],
     "roadmap":{"title":"First flight","total":8,"done":4,"milestones":[
       {"title":"Flight hardware","done":4,"acceptance":"Ready for the test crew","tasks":[
         {"id":"s1","team":"Harbor","number":1,"title":"Flight path","owner":"Planner","status":"done","tested_revision":null,"running":false},
         {"id":"s2","team":"Atlas","number":1,"title":"Crew roster","owner":null,"status":"done","tested_revision":null,"running":false},
         {"id":"s3","team":"Atlas","number":2,"title":"Payload","owner":"Builder","status":"done","tested_revision":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","running":false},
         {"id":"s4","team":"Harbor","number":2,"title":"Launch computer","owner":"Builder","status":"done","tested_revision":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","running":true}]},
       {"title":"Launch","done":0,"acceptance":"Flight confirmed","tasks":[
         {"id":"s5","team":"Atlas","number":3,"title":"Review","owner":"QA","status":"review","tested_revision":"cccccccccccccccccccccccccccccccccccccccc","running":false},
         {"id":"s6","team":"Harbor","number":3,"title":"Final checks","owner":"Operator","status":"in_progress","tested_revision":null,"running":false},
         {"id":"s7","team":"Atlas","number":4,"title":"Countdown","owner":null,"status":"todo","tested_revision":null,"running":false},
         {"id":"s8","team":"Saknas","number":9,"title":"Uppgiften är inte tillgänglig","owner":null,"status":"missing","tested_revision":null,"running":false}]}
     ]}}
    """

    private func decode(_ source: String) throws -> TeamDetail {
        try Response.decode(TeamDetail.self, status: 200, body: Data(source.utf8))
    }

    func testRoadmapRefreshDistinguishesAReusedNumberWithDifferentIdentity() throws {
        let detail = try decode(project)
        XCTAssertEqual(detail.tasks.count, 1)
        XCTAssertEqual(detail.goal?.total, 192)
        let goal = try XCTUnwrap(detail.roadmap)
        XCTAssertEqual(goal.total, 8)
        XCTAssertEqual(goal.done, 4)
        XCTAssertEqual(goal.milestones.map(\.done), [4, 0])
        XCTAssertEqual(goal.milestones.last?.tasks.last?.status, "missing")
        let updated = try decode(project.replacingOccurrences(of: #""s1""#, with: #""replacement""#))
        XCTAssertFalse(detail == updated, "A new saved link must invalidate the old Mac view")
    }

    func testInspectorCountsAllLinkedStepsInsteadOfTheBoardOrRecentActivity() throws {
        let goal = try XCTUnwrap(decode(project).roadmap)
        let progress = try XCTUnwrap(RoadmapProgress(goal))
        XCTAssertEqual(progress.total, 8)
        XCTAssertEqual(progress.done, 4)
        XCTAssertEqual(progress.tested, 3)
        XCTAssertEqual(progress.running, 1)
        XCTAssertEqual(progress.missing, 1)
        XCTAssertEqual(progress.stages.last?.items[1].step.owner, "Operator")
    }

    func testMissingAndWorkingLabelsFollowTheSelectedLanguage() {
        for language in ["en", "sv", "ar"] {
            let words = Words(language)
            XCTAssertEqual(words.status("missing"), words("Unavailable"))
            XCTAssertEqual(words.status("inprogress"), words("Working"))
            XCTAssertEqual(words.status("in_progress"), words("Working"))
        }
    }

    @MainActor
    func testNarrowInspectorShowsBothProjectAndTaskNumber() async throws {
        let first = try await render(project)
        let repeatRender = try await render(project)
        XCTAssertTrue(first == repeatRender, "The image comparison must start from a stable frame")
        let otherTeam = project.replacingOccurrences(of: #""team":"Harbor","number":1"#,
                                                      with: #""team":"Delta","number":1"#)
        let otherNumber = project.replacingOccurrences(of: #""team":"Harbor","number":1"#,
                                                        with: #""team":"Harbor","number":17"#)
        let moved = try await render(otherTeam)
        let renumbered = try await render(otherNumber)
        XCTAssertTrue(first != moved, "A linked task from another project must identify its project")
        XCTAssertTrue(first != renumbered, "A linked task must identify its number")
        if let folder = ProcessInfo.processInfo.environment["ANTON_SCREENSHOTS"] {
            let output = URL(fileURLWithPath: folder, isDirectory: true)
            try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            try first.write(to: output.appendingPathComponent("roadmap.png"), options: .atomic)
        }
    }

    @MainActor
    private func render(_ source: String) async throws -> Data {
        _ = NSApplication.shared
        let model = Workspace(vault: MemoryVault(), transport: RoadmapHost(project: source))
        await model.pair("https://pc.example.test/?k=" + String(repeating: "a", count: 64))
        await model.open(.team("p"))
        XCTAssertNotNil(model.state.detail?.roadmap)
        let box = CGRect(x: 0, y: 0, width: 275, height: 1180)
        let panel = ProjectPanel(model: model)
            .environment(\.words, Words("en"))
            .environment(\.colorScheme, .dark)
            .frame(width: box.width, height: box.height)
        let root = NSHostingView(rootView: panel)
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
        XCTAssertGreaterThan(png.count, 15_000)
        return png
    }
}
