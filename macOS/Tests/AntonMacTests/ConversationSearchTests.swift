import AppKit
import Combine
import JarvisKit
import SwiftUI
import XCTest
@testable import AntonMac

private actor SearchHost: HostTransport {
    private(set) var requests = [URLRequest]()
    private var gate: CheckedContinuation<Void, Never>?
    private var heldPath: String?
    private var heldStatus = 200
    private var dashboardStatus = 200
    func dashboard(_ status: Int) { dashboardStatus = status }
    private var badPage = false
    func wrongBoundary() { badPage = true }
    func hold(_ path: String, status: Int = 200) { heldPath = path; heldStatus = status }
    func release() { heldPath = nil; gate?.resume(); gate = nil }
    var waiting: Bool { gate != nil }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        requests.append(request)
        let path = request.url?.path
        if let heldPath, path == heldPath {
            let code = heldStatus
            self.heldPath = nil
            await withCheckedContinuation { gate = $0 }
            if code != 200 { return (code, Data()) }
        }
        let response: String
        switch path {
        case "/api/state" where dashboardStatus != 200: return (dashboardStatus, Data())
        case "/api/state":
            response = """
            {"teams":[{"id":"home","jarvis":true,"name":"Private"},{"id":"p","name":"Atlas","launched":true,"unread":1}],
             "jarvis_team":"home","jarvis":[{"id":"now","from":"assistant","to":"user","text":"Latest","at":500}],
             "supports_read_through":true}
            """
        case "/api/search" where request.url?.query == "q=fail": return (503, Data())
        case "/api/search" where request.url?.query == "q=old":
            response = #"{"hits":[{"id":"old","team":"jarvis","text":"Expired","at":1}]}"#
        case "/api/search":
            response = """
            {"hits":[
             {"id":"hit","team":"jarvis","team_name":"Private","from":"Reviewer","text":"Flight briefing","at":300},
             {"id":"hit","team":"p","team_name":"Cached title","from":"Lead","text":"Flight checks","at":250},
             {"id":"hit","team":"p","text":"Duplicate","at":250},
             {"id":"internal","team":"home","text":"Hidden","at":220},
             {"id":"gone","team":"missing","text":"Removed","at":210},
             {"id":"","team":"p","text":"No boundary","at":200}]}
            """
        case "/api/team":
            response = """
            {"id":"p","name":"Atlas","launched":true,"members":[{"id":"member","name":"Pilot","lead":true}],
             "messages":[{"id":"new","from":"Pilot","to":"user","text":"Recent","at":510}]}
            """
        case "/api/history" where request.url?.query == "team=home&until=now":
            response = #"{"team":"home","messages":[{"id":"now","from":"assistant","to":"user","text":"Earlier copy","at":500}]}"#
        case "/api/history":
            let team = request.url?.query?.hasPrefix("team=p&") == true ? "p" : "home"
            let id = badPage ? "not-the-hit" : "hit"
            response = """
            {"team":"\(team)","messages":[{"id":"earlier","from":"user","to":"Pilot","text":"Earlier","at":100},
                {"id":"\(id)","from":"lead","to":"user","text":"Flight","at":\(team == "p" ? 250 : 300)}]}
            """
        default: return (404, Data())
        }
        return (200, Data(response.utf8))
    }
}

private struct SearchResetHost: HostTransport {
    let dashboard = FixtureHost()
    let searches = SearchHost()

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        if request.url?.path == "/api/search" { return try await searches.load(request) }
        return try await dashboard.load(request)
    }
}

private final class SearchInput: ObservableObject {
    @Published var text = ""
}

private struct SearchWindow: View {
    let model: Workspace
    @ObservedObject var input: SearchInput

    var body: some View {
        ConversationSearchView(model: model, presented: .constant(true), query: $input.text)
    }
}

final class ConversationSearchTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)

    @MainActor
    func testRefusalAndRenewalClearTheQueryButKeepTheDraftAndIgnoreLateReplies() async throws {
        for refusal in [401, 403] {
            let host = SearchResetHost()
            let model = Workspace(vault: MemoryVault(), transport: host)
            await model.pair(link)
            model.draft.text = "Unsent"
            model.searchQuery = "Flight"
            await model.searchConversations(model.searchQuery)
            XCTAssertEqual(model.searchHits.count, 2)
            await host.dashboard.respond(with: 503)
            await model.refresh()
            XCTAssertEqual(model.searchQuery, "Flight")
            XCTAssertEqual(model.searchHits.count, 2)
            await host.dashboard.respond(with: 200)
            await model.refresh()

            model.searchQuery = "old"
            await host.searches.hold("/api/search", status: refusal == 401 ? 200 : 403)
            let old = Task { await model.searchConversations(model.searchQuery) }
            for _ in 0..<300 {
                if await host.searches.waiting { break }
                try await Task.sleep(for: .milliseconds(5))
            }
            guard await host.searches.waiting else {
                old.cancel()
                await host.searches.release()
                await old.value
                XCTFail("The old search did not reach the sample host in time")
                return
            }
            await host.dashboard.respond(with: refusal)
            await model.refresh()
            XCTAssertNotNil(model.refusal)
            XCTAssertEqual(model.searchQuery, "")
            XCTAssertTrue(model.searchHits.isEmpty)
            XCTAssertFalse(model.searching)

            model.searchQuery = "During refusal"
            await host.dashboard.respond(with: 200)
            await host.dashboard.holdNextResponse()
            let renewal = Task { await model.pair("https://pc.example.test/?k=" + String(repeating: "b", count: 64)) }
            for _ in 0..<300 {
                if await host.dashboard.waiting { break }
                try await Task.sleep(for: .milliseconds(5))
            }
            guard await host.dashboard.waiting else {
                renewal.cancel()
                await host.dashboard.releaseResponse()
                await host.searches.release()
                await renewal.value
                await old.value
                XCTFail("The renewed connection did not reach the sample host in time")
                return
            }
            XCTAssertEqual(model.searchQuery, "")
            model.searchQuery = "During renewal"
            await host.dashboard.releaseResponse()
            await renewal.value
            XCTAssertEqual(model.searchQuery, "")
            model.searchQuery = "Flight checks"
            await model.searchConversations(model.searchQuery)
            await host.searches.release()
            await old.value
            XCTAssertEqual(model.searchQuery, "Flight checks")
            XCTAssertEqual(model.searchHits.map(\.title), ["Anton", "Atlas"])
            XCTAssertNil(model.refusal)
            XCTAssertNil(model.searchIssue)
            XCTAssertEqual(model.draft.text, "Unsent")
            XCTAssertEqual(model.chat, .jarvis)
        }
    }

    @MainActor
    func testSidebarExposesTheLocalizedConversationSearchControl() async throws {
        let first = try await sidebar(search: "Search conversations")
        let same = try await sidebar(search: "Search conversations")
        let changed = try await sidebar(search: "Find a message")
        XCTAssertTrue(first == same, "The sidebar comparison must exclude the animated header")
        XCTAssertTrue(first != changed, "The Mac sidebar has no visible localized conversation search control")
    }

    @MainActor
    private func sidebar(search: String) async throws -> Data {
        _ = NSApplication.shared
        let model = Workspace(vault: MemoryVault(), transport: FixtureHost())
        await model.pair(link)
        let catalog = LanguageCatalog(languages: [.init(id: "en", name: "English", rtl: false)],
                                      messages: ["Search conversations": [search]])
        let box = CGRect(x: 0, y: 0, width: 890, height: 610)
        let desktop = Desktop(model: model)
            .environment(\.words, Words("en", catalog: catalog))
            .environment(\.colorScheme, .dark)
            .frame(width: box.width, height: box.height)
        let root = NSHostingView(rootView: desktop)
        let window = NSWindow(contentRect: box, styleMask: .borderless, backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: .darkAqua)
        window.contentView = root
        defer { window.contentView = nil }
        root.frame = box
        root.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(260))
        root.layoutSubtreeIfNeeded()
        root.displayIfNeeded()
        let panel = CGRect(x: 0, y: root.isFlipped ? 76 : box.height - 316, width: 214, height: 240)
        let bitmap = try XCTUnwrap(root.bitmapImageRepForCachingDisplay(in: panel))
        root.cacheDisplay(in: panel, to: bitmap)
        let png = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        XCTAssertGreaterThan(png.count, 1_500)
        return png
    }

    @MainActor
    func testSearchUsesExactHostBoundariesAndNeverMarksNewerRowsRead() async throws {
        let host = SearchHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        model.draft.text = "Keep the main draft"
        await model.searchConversations("   ")
        await model.searchConversations("  flyg & å?  ")
        XCTAssertEqual(model.searchHits.map(\.title), ["Anton", "Atlas"])
        XCTAssertEqual(model.searchHits.map(\.preview), ["Flight briefing", "Flight checks"])
        let project = try XCTUnwrap(model.searchHits.last)
        let opened = await model.openSearchHit(project)
        XCTAssertTrue(opened)
        XCTAssertEqual(model.chat, .team("p"))
        XCTAssertEqual(model.lines.map(\.id), ["earlier", "hit"])
        XCTAssertNil(model.latestReplyID)
        await model.readVisible("new", in: .team("p"))
        model.draft.text = "Keep the project draft"
        await model.searchConversations("Flight")
        let main = try XCTUnwrap(model.searchHits.first)
        let returned = await model.openSearchHit(main)
        XCTAssertTrue(returned)
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertEqual(model.pageID, "hit")
        XCTAssertEqual(model.draft.text, "Keep the main draft")
        model.showLatest()
        XCTAssertEqual(model.lines.map(\.id), ["now"])
        await model.open(.team("p"))
        XCTAssertEqual(model.draft.text, "Keep the project draft")
        let all = await host.requests
        let queries = all.filter { $0.url?.path == "/api/search" }.compactMap { $0.url?.query }
        XCTAssertEqual(queries, ["q=flyg%20%26%20%C3%A5%3F", "q=Flight"])
        let pages = all.filter { $0.url?.path == "/api/history" }.compactMap { $0.url?.query }
        XCTAssertEqual(pages, ["team=p&until=hit", "team=home&until=hit"])
        XCTAssertFalse(all.contains { $0.httpMethod == "POST" })
    }

    @MainActor
    func testLateSearchAndWrongHistoryCannotDisplaceTheCurrentChat() async throws {
        let host = SearchHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await host.hold("/api/search")
        let first = Task { await model.searchConversations("old") }
        for _ in 0..<300 {
            if await host.waiting { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let waiting = await host.waiting
        await model.searchConversations("Flight")
        await host.release()
        await first.value
        XCTAssertTrue(waiting)
        XCTAssertEqual(model.searchHits.map(\.title), ["Anton", "Atlas"])
        let hit = try XCTUnwrap(model.searchHits.last)
        await host.wrongBoundary()
        let opened = await model.openSearchHit(hit)
        XCTAssertFalse(opened)
        XCTAssertNotNil(model.searchIssue)
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertFalse(model.readingHistory)
    }

    @MainActor
    func testRenewalDiscardsOldSearchTeamAndHistoryRepliesOnTheSameComputer() async throws {
        let renewed = "https://pc.example.test/?k=" + String(repeating: "b", count: 64)
        for route in ["/api/search", "/api/team", "/api/history", "earlier"] {
            for status in [200, 401, 403] {
                let host = SearchHost()
                let model = Workspace(vault: MemoryVault(), transport: host)
                await model.pair(link)
                let connection = model.connectionID
                model.draft.text = "Unsent"
                await model.searchConversations("Flight")
                let hit = try XCTUnwrap(model.searchHits.last)
                await host.hold(route == "earlier" ? "/api/history" : route, status: status)
                let pending = Task {
                    switch route {
                    case "/api/search": await model.searchConversations("old")
                    case "earlier": await model.earlier()
                    default: _ = await model.openSearchHit(hit)
                    }
                }
                for _ in 0..<300 {
                    if await host.waiting { break }
                    try await Task.sleep(for: .milliseconds(5))
                }
                let waiting = await host.waiting
                XCTAssertTrue(waiting, route)
                await host.dashboard(401)
                await model.refresh()
                XCTAssertNotNil(model.refusal)
                await host.dashboard(200)
                await model.pair(renewed)
                XCTAssertNotEqual(model.connectionID, connection)
                XCTAssertFalse(model.searching)
                XCTAssertFalse(model.loadingHistory)
                await host.release()
                await pending.value
                XCTAssertTrue(model.online, "\(route) \(status)")
                XCTAssertNil(model.refusal)
                XCTAssertNil(model.alert)
                XCTAssertNil(model.searchIssue)
                XCTAssertTrue(model.searchHits.isEmpty)
                XCTAssertEqual(model.chat, .jarvis)
                XCTAssertEqual(model.draft.text, "Unsent")
                XCTAssertFalse(model.readingHistory)
                let opened = await model.openSearchHit(hit)
                XCTAssertFalse(opened)
                let history = await host.requests.filter { $0.url?.path == "/api/history" }
                XCTAssertEqual(history.count, route == "earlier" || route == "/api/history" ? 1 : 0)
            }
        }
    }

    @MainActor
    func testRenewalKeepsTheVisiblePageButNotAnOldResultForTheSameMatch() async throws {
        let host = SearchHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.searchConversations("Flight")
        let project = try XCTUnwrap(model.searchHits.last)
        let opened = await model.openSearchHit(project)
        XCTAssertTrue(opened)
        model.draft.text = "Keep the project draft"
        await model.searchConversations("Flight")
        let old = try XCTUnwrap(model.searchHits.first)
        await host.dashboard(403)
        await model.refresh()
        let connection = model.connectionID
        let renewed = "https://pc.example.test/?k=" + String(repeating: "b", count: 64)
        await model.pair(renewed)
        XCTAssertEqual(model.connectionID, connection, "A refused key did not replace the connection")
        XCTAssertNotNil(model.refusal)
        await host.dashboard(200)
        await model.pair(renewed)
        XCTAssertTrue(model.online)
        XCTAssertTrue(model.searchHits.isEmpty)
        XCTAssertEqual(model.chat, .team("p"))
        XCTAssertEqual(model.pageID, "hit")
        XCTAssertEqual(model.lines.map(\.id), ["earlier", "hit"])
        XCTAssertEqual(model.draft.text, "Keep the project draft")
        await model.searchConversations("Flight")
        let fresh = try XCTUnwrap(model.searchHits.first)
        XCTAssertNotEqual(old.id, fresh.id)
        let staleOpen = await model.openSearchHit(old)
        XCTAssertFalse(staleOpen)
        let currentOpen = await model.openSearchHit(fresh)
        XCTAssertTrue(currentOpen)
        XCTAssertEqual(model.chat, .jarvis)
    }

    @MainActor
    func testPreviousHostCannotPublishSearchResultsOrOpenHistoryAfterPairingAgain() async throws {
        for route in ["/api/search", "/api/history"] {
            let host = SearchHost()
            let model = Workspace(vault: MemoryVault(), transport: host)
            await model.pair(link)
            await model.searchConversations("Flight")
            let hit = try XCTUnwrap(model.searchHits.last)
            await host.hold(route, status: route == "/api/search" ? 200 : 401)
            let pending = Task {
                if route == "/api/search" { await model.searchConversations("old") }
                else { _ = await model.openSearchHit(hit) }
            }
            for _ in 0..<300 {
                if await host.waiting { break }
                try await Task.sleep(for: .milliseconds(5))
            }
            let waiting = await host.waiting
            model.disconnect()
            await model.pair(link.replacingOccurrences(of: "pc.", with: "second."))
            await host.release()
            await pending.value
            XCTAssertTrue(waiting)
            XCTAssertTrue(model.searchHits.isEmpty)
            let opened = await model.openSearchHit(hit)
            XCTAssertFalse(opened)
            XCTAssertEqual(model.host, "second.example.test")
            XCTAssertEqual(model.chat, .jarvis)
            XCTAssertNil(model.alert)
            XCTAssertNil(model.searchIssue)
            let all = await host.requests
            XCTAssertFalse(all.contains { $0.url?.host == "second.example.test" && $0.url?.path != "/api/state" })
        }
    }

    @MainActor
    func testFailedAndRepeatedSearchInvalidateEveryOldButton() async throws {
        let host = SearchHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.searchConversations("Flight")
        let old = try XCTUnwrap(model.searchHits.last)
        await model.searchConversations("fail")
        XCTAssertTrue(model.searchHits.isEmpty)
        XCTAssertNotNil(model.searchIssue)
        await model.searchConversations("Flight")
        XCTAssertNil(model.searchIssue)
        let stale = await model.openSearchHit(old)
        XCTAssertFalse(stale)
        let active = try XCTUnwrap(model.searchHits.first)
        model.closeSearch()
        let afterClose = await model.openSearchHit(active)
        XCTAssertFalse(afterClose)
        let requests = await host.requests
        XCTAssertFalse(requests.contains { $0.url?.path == "/api/history" })
    }

    @MainActor
    func testSearchSheetDisplaysTheTwoDistinctChats() async throws {
        _ = NSApplication.shared
        let host = SearchHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let input = SearchInput()
        let sheet = SearchWindow(model: model, input: input)
            .environment(\.colorScheme, .dark).environment(\.words, Words("en"))
        let box = CGRect(x: 0, y: 0, width: 530, height: 260)
        let root = NSHostingView(rootView: sheet.frame(width: box.width, height: box.height).background(Palette(dark: true).surface))
        let window = NSWindow(contentRect: box, styleMask: .borderless, backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: .darkAqua)
        window.contentView = root
        // A cached off-screen layout does not exercise the sheet's lifecycle.
        // Present an empty field first, then change its binding as typing does.
        window.orderFront(nil)
        defer {
            window.orderOut(nil)
            window.contentView = nil
        }
        XCTAssertTrue(window.isVisible)
        root.frame = box
        root.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(120))
        input.text = "Flight"
        for _ in 0..<300 {
            if !model.searchHits.isEmpty { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let queries = await host.requests.filter { $0.url?.path == "/api/search" }
        XCTAssertEqual(queries.compactMap { $0.url?.query }, ["q=Flight"])
        XCTAssertNil(model.searchIssue)
        XCTAssertFalse(model.searching)
        XCTAssertEqual(model.searchHits.count, 2)
        root.layoutSubtreeIfNeeded()
        root.displayIfNeeded()
        let bitmap = try XCTUnwrap(root.bitmapImageRepForCachingDisplay(in: box))
        root.cacheDisplay(in: box, to: bitmap)
        let png = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        XCTAssertGreaterThan(png.count, 5_000)
        if let folder = ProcessInfo.processInfo.environment["ANTON_SCREENSHOTS"] {
            let output = URL(fileURLWithPath: folder, isDirectory: true)
            try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            try png.write(to: output.appendingPathComponent("conversation-search.png"), options: .atomic)
        }

        // The Mac keeps its single window when the connection is renewed.
        let prior = model.searchHits
        await host.dashboard(401)
        await model.refresh()
        await host.dashboard(200)
        await model.pair("https://pc.example.test/?k=" + String(repeating: "b", count: 64))
        XCTAssertTrue(window.isVisible)
        XCTAssertTrue(model.searchHits.isEmpty)
        input.text = "Flight checks"
        for _ in 0..<300 {
            if !model.searchHits.isEmpty { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertEqual(model.searchHits.map(\.title), ["Anton", "Atlas"])
        XCTAssertTrue(Set(prior.map(\.id)).isDisjoint(with: model.searchHits.map(\.id)))
        XCTAssertTrue(model.online)
        XCTAssertNil(model.refusal)
    }
}
