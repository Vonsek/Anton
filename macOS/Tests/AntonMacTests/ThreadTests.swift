import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

private actor ThreadHost: HostTransport {
    private(set) var writes: [(path: String, body: [String: String], delivery: String?)] = []
    private var threads = ["home-a"]
    private var dropSay = false
    private var dropThread = false
    private var older = false
    func loseNextThread() { dropThread = true }
    func loseNextMessage() { dropSay = true }
    func emulateOlderHost() { older = true }
    func remove(_ id: String) { threads.removeAll { $0 == id } }

    private struct Fields: Decodable { let text: String?; let team: String?; let project: String? }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        let path = request.url?.path ?? ""
        if let body = request.httpBody {
            let fields = try JSONDecoder().decode(Fields.self, from: body)
            var values = [String: String]()
            values["text"] = fields.text
            values["team"] = fields.team
            values["project"] = fields.project
            writes.append((path, values, request.value(forHTTPHeaderField: "Idempotency-Key")))
        }
        switch path {
        case "/api/state":
            let flag = older ? "" : #","thread":false"#
            let rows = older ? "" : threads.map {
                #",{"id":"\#($0)","name":"Ny tråd","launched":false,"thread":true,"project":"atlas","lead_busy":true,"activity":"Reads a file"}"#
            }.joined()
            let folders = older ? "" : #""projects":[{"path":"sample/project","name":"project"}],"#
            return (200, Data(#"{\#(folders)"jarvis_team":"home","teams":[{"id":"home","jarvis":true\#(flag)},{"id":"p","name":"Atlas","launched":true\#(flag)}\#(rows)],"jarvis":[]}"#.utf8))
        case "/api/team":
            let id = request.url?.query?.replacingOccurrences(of: "id=", with: "") ?? ""
            return (200, Data(#"{"id":"\#(id)","launched":false,"messages":[]}"#.utf8))
        case "/api/new-thread":
            if !threads.contains("home-b") { threads.append("home-b") }
            if dropThread {
                dropThread = false
                throw URLError(.networkConnectionLost)
            }
            return (200, Data(#"{"ok":true,"message":"home-b"}"#.utf8))
        case "/api/archive-thread":
            threads.removeAll { $0 == writes.last?.body["team"] }
            return (200, Data(#"{"ok":true}"#.utf8))
        case "/api/say" where dropSay:
            dropSay = false
            throw URLError(.networkConnectionLost)
        default:
            return (200, Data(#"{"ok":true}"#.utf8))
        }
    }
}

final class ThreadTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)

    @MainActor
    func testANewThreadOpensAndAcceptsAMessageWhileAnotherWorks() async {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertTrue(model.supportsThreads)
        await model.newThread()
        XCTAssertEqual(model.chat, .team("home-b"))
        XCTAssertTrue(model.inThread)
        model.draft.text = "Plan the trip"
        XCTAssertTrue(model.canSend, "a thread starts with its first message")
        await model.send()
        let sent = await host.writes.last
        XCTAssertEqual(sent?.path, "/api/say")
        XCTAssertEqual(sent?.body["team"], "home-b")
        XCTAssertNotNil(sent?.delivery)
        XCTAssertTrue(model.draft.text.isEmpty)
    }

    @MainActor
    func testARepeatedRequestAfterALostAnswerAsksForTheSameThread() async throws {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let project = try XCTUnwrap(model.state.snapshot?.projects.first)
        await host.loseNextThread()
        await model.newThread(in: project)
        XCTAssertEqual(model.chat, .jarvis)
        await model.refresh()
        await model.newThread(in: project)
        XCTAssertEqual(model.chat, .team("home-b"))
        await model.newThread(in: project)
        let asked = await host.writes.filter { $0.path == "/api/new-thread" }
        XCTAssertEqual(asked.map { $0.body["project"] }, Array(repeating: "sample/project", count: 3))
        XCTAssertNotNil(asked[0].delivery)
        XCTAssertEqual(asked[0].delivery, asked[1].delivery)
        XCTAssertNotEqual(asked[1].delivery, asked[2].delivery, "the next thread is a new one")
    }

    @MainActor
    func testDraftsAndPairingSurviveARestartButNotADisconnect() async {
        let vault = MemoryVault()
        let first = Workspace(vault: vault, transport: ThreadHost())
        await first.pair(link)
        first.draft.text = "Main"
        await first.open(.team("home-a"))
        first.draft.text = "Thread"

        let second = Workspace(vault: vault, transport: ThreadHost())
        await second.restore()
        XCTAssertTrue(second.paired)
        XCTAssertEqual(second.draft.text, "Main")
        await second.open(.team("home-a"))
        XCTAssertEqual(second.draft.text, "Thread")
        await second.send()
        XCTAssertEqual(vault.draftTexts, ["": "Main"])
        second.disconnect()
        XCTAssertTrue(vault.draftTexts.isEmpty)
    }

    @MainActor
    func testEveryThreadKeepsItsOwnDraftAndArchiveRemovesOnlyOne() async {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        model.draft.text = "Main"
        await model.open(.team("home-a"))
        XCTAssertTrue(model.draft.text.isEmpty)
        model.draft.text = "Thread"
        await model.open(.jarvis)
        XCTAssertEqual(model.draft.text, "Main")
        await model.open(.team("home-a"))
        XCTAssertEqual(model.draft.text, "Thread")
        await model.archiveThread("home-a")
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertEqual(model.draft.text, "Main")
        XCTAssertTrue(model.state.threads.isEmpty)
        XCTAssertNil(model.alert)
    }

    @MainActor
    func testAProjectCannotBeArchivedAsAThread() async {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.archiveThread("p")
        let writes = await host.writes
        XCTAssertTrue(writes.isEmpty)
    }

    @MainActor
    func testAThreadArchivedElsewhereReturnsToTheMainChat() async {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("home-a"))
        await host.remove("home-a")
        await model.refresh()
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertEqual(model.alert, "The thread is archived")
    }

    @MainActor
    func testOlderHostKeepsItsProjectsWithoutThreadControls() async {
        let host = ThreadHost()
        await host.emulateOlderHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertFalse(model.supportsThreads)
        await model.newThread()
        let writes = await host.writes
        XCTAssertTrue(writes.isEmpty)
        XCTAssertEqual(model.state.rows.map(\.name), ["Anton", "Atlas"])
    }

    @MainActor
    func testSpokenTextIsSentOnceAndSurvivesALostAnswer() async {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await host.loseNextMessage()
        await model.dictate("Call the garage", into: .jarvis)
        XCTAssertEqual(model.draft.text, "Call the garage")
        await model.send()
        let sent = await host.writes.filter { $0.path == "/api/say" }
        XCTAssertEqual(sent.count, 2)
        XCTAssertEqual(sent.first?.delivery, sent.last?.delivery, "the host can recognize the retry")
        XCTAssertTrue(model.draft.text.isEmpty)
    }

    @MainActor
    func testSpokenTextNeverSendsAnUnfinishedDraftOrLeavesItsThread() async {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        model.draft.text = "Unfinished"
        await model.dictate("spoken", into: .jarvis)
        XCTAssertEqual(model.draft.text, "Unfinished spoken")
        await model.dictate("later", into: .team("home-a"))
        let writes = await host.writes
        XCTAssertTrue(writes.isEmpty)
        await model.open(.team("home-a"))
        XCTAssertEqual(model.draft.text, "later")
    }

    @MainActor
    func testLiveStatusAndPlaceholderNameAreTranslated() async throws {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let words = Words("sv"), chat = ChatID.team("home-a")
        XCTAssertEqual(words.title(chat, in: model.state.snapshot), "Ny tråd")
        XCTAssertEqual(Words("en").title(chat, in: model.state.snapshot), "New thread")
        XCTAssertEqual(Words("en").live(chat, in: model.state.snapshot), "Anton is thinking… · Reads a file")
        XCTAssertNil(words.live(.jarvis, in: model.state.snapshot))
        XCTAssertEqual(Words("en").status(.team("p"), in: model.state.snapshot), "Ready")
    }

    func testOnlyWorkingMembersMakeAnOpenConversationLive() throws {
        func state(thread: Bool = false, lead: String, worker: String?) throws -> AppState {
            let extra = worker.map { #",{"id":"w","status":"\#($0)","activity":"Runs the tests"}"# } ?? ""
            let host = #"{"jarvis_team":"home","teams":[{"id":"home","jarvis":true},{"id":"p","name":"Atlas","launched":true,"status":"waiting","lead_busy":true,"working":2,"members":2,"thread":\#(thread),"activity":"Waits"}]}"#
            let team = #"{"id":"p","launched":true,"members":[{"id":"l","lead":\#(!thread),"status":"\#(lead)","activity":"Reads a file"}\#(extra)]}"#
            var state = AppState()
            state.snapshot = try Response.decode(JarvisState.self, status: 200, body: Data(host.utf8))
            state.detail = try Response.decode(TeamDetail.self, status: 200, body: Data(team.utf8))
            return state
        }
        let words = Words("en"), chat = ChatID.team("p")

        var waiting = try state(lead: "waiting", worker: "idle")
        XCTAssertNil(words.live(chat, in: waiting.current))
        XCTAssertEqual(words.status(chat, in: waiting.current), "Waiting")
        XCTAssertEqual(waiting.rows.last?.busy, false)
        XCTAssertEqual(words.preview(try XCTUnwrap(waiting.rows.last)), "Ready")
        waiting.detail = nil
        XCTAssertEqual(words.live(chat, in: waiting.current), "Lead is thinking… · Waits", "without members the summary stays")
        XCTAssertEqual(waiting.rows.last?.busy, true)

        let worker = try state(lead: "waiting", worker: "working")
        XCTAssertEqual(words.live(chat, in: worker.current), "Working · 1/2 · Runs the tests")
        XCTAssertEqual(worker.rows.last?.busy, false)
        let lead = try state(lead: "working", worker: "working")
        XCTAssertEqual(words.live(chat, in: lead.current), "Lead is thinking… · Reads a file")

        let quiet = try state(thread: true, lead: "waiting", worker: nil)
        XCTAssertNil(words.live(chat, in: quiet.current))
        XCTAssertEqual(quiet.threads.first?.busy, false)
        let thread = try state(thread: true, lead: "working", worker: nil)
        XCTAssertEqual(words.live(chat, in: thread.current), "Anton is thinking… · Reads a file")
        XCTAssertEqual(thread.threads.first?.busy, true)
    }

    func testDeviceLanguagePicksTheClosestCatalogLanguage() {
        XCTAssertEqual(Words.closest(to: ["sv-SE", "en-US"]), "sv")
        XCTAssertEqual(Words.closest(to: ["zh-Hant-TW"]), "zh-Hans")
        XCTAssertEqual(Words.closest(to: ["xx", "fr-CA"]), "fr")
        XCTAssertEqual(Words.closest(to: []), "en")
    }

    func testPreviewHidesUploadPathsEvenWhenTheyAreCut() {
        let path = "C:\\data\\uploads\\home\\1750000000000-map.png"
        XCTAssertEqual(MessageContent.preview("See this Bifogad fil: \(path)"), "See this map.png")
        XCTAssertEqual(MessageContent.preview("See this Bifogad fil: C:\\data\\uplo…"), "See this…")
        XCTAssertEqual(MessageContent.preview("Plain text"), "Plain text")
    }
}
