import AppKit
import JarvisKit
import SwiftUI
import XCTest
@testable import AntonMac

private actor RoadmapHost: HostTransport {
    let project: String
    private(set) var requests = [URLRequest]()
    init(project: String) { self.project = project }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        requests.append(request)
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

    private let boardAndGoal = """
    {"id":"p","name":"Atlas","launched":true,"roadmap_error":false,
     "goal":{"total":192,"done":190,"working":1,"planned":0,"review":1,"percent":99},
     "tasks":[
        {"n":3,"title":"Review","status":"review","who":"QA"},
        {"n":6,"title":"Prepare manifests","status":"inprogress","who":"Operator"},
        {"n":7,"title":"File the report","status":"done","who":"Builder"}],
     "roadmap":{"title":"First flight","total":2,"done":1,"milestones":[
       {"title":"Final checks","done":1,"acceptance":"Ready for the test crew","tasks":[
         {"id":"s1","team":"Harbor","number":1,"title":"Flight path","owner":"Planner","status":"done","tested_revision":"abc","running":false},
         {"id":"s2","team":"Atlas","number":3,"title":"Review","owner":"QA","status":"review","tested_revision":null,"running":false}]}
     ]}}
    """

    @MainActor
    func testLinkedGoalKeepsWholeBoardTotalsOtherWorkAndRecentFinishesVisible() async throws {
        let baseline = try await render(boardAndGoal)
        let again = try await render(boardAndGoal)
        XCTAssertTrue(baseline == again, "The board must have a stable initial frame")
        for (old, next, reason) in [
            ("Flight path", "Runway map", "The linked goal must remain visible"),
            ("Prepare manifests", "Prepare supplies", "Active work outside this goal disappeared"),
            ("Operator", "Dispatcher", "The current worker disappeared"),
            ("File the report", "Submit the report", "Recent completions disappeared"),
            (#""total":192,"done":190"#, #""total":196,"done":194"#, "The project board lost its whole-history denominator"),
        ] {
            let frame = try await render(boardAndGoal.replacingOccurrences(of: old, with: next))
            XCTAssertTrue(baseline != frame, reason)
        }
        if let folder = ProcessInfo.processInfo.environment["ANTON_SCREENSHOTS"] {
            let output = URL(fileURLWithPath: folder, isDirectory: true)
            try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            try baseline.write(to: output.appendingPathComponent("roadmap-board.png"), options: .atomic)
        }
    }

    func testBoardUsesTheHostTotalAndKeepsRecentCompletionsSeparate() throws {
        let detail = try decode(boardAndGoal)
        let board = try XCTUnwrap(ProjectBoard(detail))
        guard case .reported(let total) = board.summary else { return XCTFail("Missing the host totals") }
        XCTAssertEqual(total.total, 192)
        XCTAssertEqual(total.done, 190)
        XCTAssertEqual(board.open.map(\.number), [3, 6])
        XCTAssertEqual(board.open.last?.who, "Operator")
        XCTAssertEqual(board.recent.map(\.number), [7])
        let linked = try XCTUnwrap(detail.roadmap)
        XCTAssertEqual(linked.total, 2)
        XCTAssertEqual(linked.done, 1)
    }

    func testPartialOrMalformedBoardsNeverInferTotalsFromTheVisibleRows() throws {
        var legacy = try decode(boardAndGoal)
        legacy.goal = nil
        let board = try XCTUnwrap(ProjectBoard(legacy))
        XCTAssertEqual(board.summary, .unavailable)
        XCTAssertEqual(board.open.count, 2)
        legacy.tasks = []
        XCTAssertNil(ProjectBoard(legacy))
        for value in ["-1", "189", "193", String(Int.max)] {
            let input = boardAndGoal.replacingOccurrences(of: #""total":192"#, with: #""total":\#(value)"#)
            let invalid = try XCTUnwrap(ProjectBoard(decode(input)))
            XCTAssertEqual(invalid.summary, .inconsistent)
            XCTAssertEqual(invalid.recent.map(\.number), [7])
        }
    }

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
    func testInactiveInspectorTracksRemainDistinctAndProportionalInBothDirections() async throws {
        for (scheme, language) in [(ColorScheme.dark, "en"), (.light, "ar")] {
            let frame = try await render(project, scheme: scheme, language: language)
            let bitmap = try XCTUnwrap(NSBitmapImageRep(data: frame))
            let mirrored = Words(language).choice.rtl
            // At 275 pt, the track is 235 pt wide. Begin 5 pt inside the
            // leading cap. A badge cannot satisfy these continuous spans.
            let expected: [(Track, ClosedRange<Int>)] = [
                (.board, 104...122), (.tested, 75...91), (.running, 18...31)
            ]
            var longest = [Track: Int]()
            var contrast = [Track: Double]()
            func color(_ point: Int, _ y: Int) throws -> NSColor {
                let x = point * bitmap.pixelsWide / 275
                return try XCTUnwrap(bitmap.colorAt(x: mirrored ? bitmap.pixelsWide - 1 - x : x, y: y)?.usingColorSpace(.sRGB))
            }
            for y in 0..<bitmap.pixelsHigh {
                let fill = try color(25, y)
                guard let track = Track(fill) else { continue }
                var span = 0
                for x in stride(from: 25, to: 255, by: 2) {
                    guard Track(try color(x, y)) == track else { break }
                    span += 2
                }
                longest[track] = max(longest[track, default: 0], span)
                if span > 16 {
                    let a = luminance(fill)
                    let b = luminance(try color(220, y))
                    let ratio = (max(a, b) + 0.05) / (min(a, b) + 0.05)
                    // Measure the opaque interior of the rounded fill.
                    contrast[track] = max(contrast[track, default: 0], ratio)
                }
            }
            for (track, range) in expected {
                let span = longest[track, default: 0]
                XCTAssertTrue(range.contains(span), "\(language) \(track) occupies \(span) pt, expected \(range)")
                XCTAssertGreaterThanOrEqual(contrast[track, default: 0], 3, "Weak contrast in \(track) for \(language)")
            }
            print("Roadmap \(language) visible track spans in points: \(longest), contrast: \(contrast)")
            if mirrored, let folder = ProcessInfo.processInfo.environment["ANTON_SCREENSHOTS"] {
                let output = URL(fileURLWithPath: folder, isDirectory: true)
                try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
                try frame.write(to: output.appendingPathComponent("roadmap-light-rtl.png"), options: .atomic)
            }
        }
    }

    private enum Track: Hashable {
        case board, tested, running
        init?(_ color: NSColor) {
            let r = color.redComponent, g = color.greenComponent, b = color.blueComponent
            if r > g + 0.12 && g > b + 0.05 { self = .board }
            else if g > r + 0.17 && g > b + 0.045 { self = .tested }
            else if b > r + 0.19 && b > g + 0.10 { self = .running }
            else { return nil }
        }
    }

    private func luminance(_ pixel: NSColor) -> Double {
        func linear(_ component: CGFloat) -> Double {
            let n = Double(component)
            return n <= 0.04045 ? n / 12.92 : pow((n + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(pixel.redComponent) + 0.7152 * linear(pixel.greenComponent)
            + 0.0722 * linear(pixel.blueComponent)
    }

    @MainActor
    private func render(_ source: String, scheme: ColorScheme = .dark, language: String = "en") async throws -> Data {
        _ = NSApplication.shared
        let host = RoadmapHost(project: source)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair("https://pc.example.test/?k=" + String(repeating: "a", count: 64))
        await model.open(.team("p"))
        XCTAssertNotNil(model.state.detail?.roadmap)
        let box = CGRect(x: 0, y: 0, width: 275, height: 1180)
        let words = Words(language)
        let panel = ProjectPanel(model: model)
            .environment(\.words, words)
            .environment(\.colorScheme, scheme)
            .environment(\.layoutDirection, words.choice.rtl ? .rightToLeft : .leftToRight)
            .environment(\.locale, Locale(identifier: language))
            .frame(width: box.width, height: box.height)
        let root = NSHostingView(rootView: panel)
        let window = NSWindow(contentRect: box, styleMask: .borderless, backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        XCTAssertFalse(window.isKeyWindow)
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
        let requests = await host.requests
        XCTAssertTrue(requests.allSatisfy { $0.httpMethod == "GET" }, "Inspecting a project must be read-only")
        XCTAssertGreaterThan(png.count, 15_000)
        return png
    }
}
