import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

private actor ThreadHost: HostTransport {
    private(set) var writes: [(path: String, body: [String: String], delivery: String?)] = []
    private var threads = ["home-a"]
    private var dropSay = false
    private var refusals = [Int]()
    func refuse(_ statuses: [Int]) { refusals = statuses }
    private var dropThread = false
    private var delayThread = false
    private var threadGate: CheckedContinuation<Void, Never>?
    var awaitingThreadReply: Bool { threadGate != nil }
    func holdNextThreadReply() { delayThread = true }
    func releaseThreadReply() {
        delayThread = false
        threadGate?.resume()
        threadGate = nil
    }
    private var older = false
    private var projectHidden = false
    func hideProject() { projectHidden = true }
    private var busy = true
    func finish() { busy = false }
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
                #",{"id":"\#($0)","name":"Ny tråd","launched":false,"thread":true,"project":"atlas","lead_busy":\#(busy),"activity":"Reads a file"}"#
            }.joined()
            let folders = older || projectHidden ? "" : #""projects":[{"path":"sample/project","name":"project"}],"#
            return (200, Data(#"{\#(folders)"jarvis_team":"home","teams":[{"id":"home","jarvis":true\#(flag)},{"id":"p","name":"Atlas","launched":true\#(flag)}\#(rows)],"jarvis":[]}"#.utf8))
        case "/api/team":
            let id = request.url?.query?.replacingOccurrences(of: "id=", with: "") ?? ""
            return (200, Data(#"{"id":"\#(id)","launched":false,"messages":[]}"#.utf8))
        case "/api/new-thread":
            if !threads.contains("home-b") { threads.append("home-b") }
            if delayThread { await withCheckedContinuation { threadGate = $0 } }
            if dropThread {
                dropThread = false
                throw URLError(.networkConnectionLost)
            }
            return (200, Data(#"{"ok":true,"message":"home-b"}"#.utf8))
        case "/api/archive-thread":
            threads.removeAll { $0 == writes.last?.body["team"] }
            return (200, Data(#"{"ok":true}"#.utf8))
        case "/api/say" where !refusals.isEmpty:
            return (refusals.removeFirst(), Data(#"{"error":"Refused"}"#.utf8))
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
    func testQueuedCreationRejectsAnotherComputerVisitAndMissingFolder() async throws {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let original = model.threadMenu
        let folder = try XCTUnwrap(model.state.snapshot?.projects.first)
        model.disconnect()
        await model.pair(link.replacingOccurrences(of: "pc.", with: "other."))
        XCTAssertEqual(model.state.snapshot?.projects.first, folder, "The same path exists on both computers")
        await model.newThread(in: folder, from: original)
        await model.newThread(from: original)
        let beforeVisit = model.threadMenu
        await model.open(.team("home-a"))
        await model.open(.jarvis)
        await model.newThread(in: folder, from: beforeVisit)
        let beforeRemoval = model.threadMenu
        await host.hideProject()
        await model.refresh()
        XCTAssertTrue(model.supportsThreads)
        XCTAssertTrue(model.state.snapshot?.projects.isEmpty == true)
        await model.newThread(in: folder, from: beforeRemoval)
        let stale = await host.writes.filter { $0.path == "/api/new-thread" }
        XCTAssertTrue(stale.isEmpty)
        XCTAssertEqual(model.chat, .jarvis)
        await model.newThread(from: model.threadMenu)
        let fresh = await host.writes.filter { $0.path == "/api/new-thread" }
        XCTAssertEqual(fresh.count, 1)
        XCTAssertNil(fresh.first?.body["project"])
    }

    @MainActor
    func testANewThreadOpensAndAcceptsAMessageWhileAnotherWorks() async {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertTrue(model.supportsThreads)
        await model.newThread(from: model.threadMenu)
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
    func testOpeningTheMainChatFromTheListCanLeaveTheSameModelChatSelected() async {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertEqual(model.chat, .jarvis)
        let opened = await model.newThread(from: model.threadMenu) { false }
        XCTAssertNil(opened)
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertTrue(model.state.snapshot?.team("home-b")?.isThread == true)
        let writes = await host.writes.filter { $0.path == "/api/new-thread" }
        XCTAssertEqual(writes.count, 1, "The host already accepted the creation")
    }

    @MainActor
    func testCreatedThreadRemainsListedWithoutOverridingLaterNavigation() async throws {
        for choice in [ChatID.jarvis, .team("home-a"), .team("p")] {
            let host = ThreadHost()
            let model = Workspace(vault: MemoryVault(), transport: host)
            await model.pair(link)
            await model.open(.team("p"))
            let project = try XCTUnwrap(model.state.snapshot?.projects.first)
            await host.holdNextThreadReply()
            let menu = model.threadMenu
            let creating = Task { await model.newThread(in: project, from: menu) }
            for _ in 0..<200 {
                if await host.awaitingThreadReply { break }
                try await Task.sleep(for: .milliseconds(5))
            }
            let waiting = await host.awaitingThreadReply
            XCTAssertTrue(waiting)
            if choice == .team("p") { await model.open(.jarvis) }
            await model.open(choice)
            model.draft.text = "Stay here"
            await host.releaseThreadReply()
            let opened = await creating.value
            XCTAssertNil(opened)
            XCTAssertEqual(model.chat, choice)
            XCTAssertEqual(model.draft.text, "Stay here")
            XCTAssertTrue(model.state.snapshot?.team("home-b")?.isThread == true)
            let first = await host.writes.filter { $0.path == "/api/new-thread" }
            XCTAssertEqual(first.count, 1)

            let next = await model.newThread(in: project, from: model.threadMenu)
            XCTAssertEqual(next, .team("home-b"))
            XCTAssertEqual(model.chat, next)
            let attempts = await host.writes.filter { $0.path == "/api/new-thread" }
            XCTAssertEqual(attempts.count, 2)
            XCTAssertNotNil(first.first?.delivery)
            XCTAssertNotEqual(first.first?.delivery, attempts.last?.delivery, "A confirmed creation is not a lost reply")
        }
    }

    @MainActor
    func testARepeatedRequestAfterALostAnswerAsksForTheSameThread() async throws {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let project = try XCTUnwrap(model.state.snapshot?.projects.first)
        await host.loseNextThread()
        await model.newThread(in: project, from: model.threadMenu)
        XCTAssertEqual(model.chat, .jarvis)
        await model.refresh()
        await model.newThread(in: project, from: model.threadMenu)
        XCTAssertEqual(model.chat, .team("home-b"))
        await model.newThread(in: project, from: model.threadMenu)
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
    func testArchivingAsksOnlyWhenWorkOrADraftWouldBeLost() async {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertTrue(model.archivingLosesSomething("home-a"), "Anton is working in it")
        await host.finish()
        await model.refresh()
        XCTAssertFalse(model.archivingLosesSomething("home-a"))
        await model.open(.team("home-a"))
        model.draft.text = "Not sent"
        await model.open(.jarvis)
        XCTAssertTrue(model.archivingLosesSomething("home-a"))
    }

    @MainActor
    func testOlderHostKeepsItsProjectsWithoutThreadControls() async {
        let host = ThreadHost()
        await host.emulateOlderHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertFalse(model.supportsThreads)
        await model.newThread(from: model.threadMenu)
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

    @MainActor
    func testAFullQueueIsRetriedWithTheSameIDButARefusalIsNot() async {
        let host = ThreadHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await host.refuse([503])
        model.draft.text = "Hello"
        await model.send()
        XCTAssertNil(model.alert)
        XCTAssertTrue(model.draft.text.isEmpty)
        await host.refuse([403])
        model.draft.text = "Again"
        await model.send()
        XCTAssertNotNil(model.alert)
        XCTAssertTrue(model.paired, "one refused command does not end the pairing")
        XCTAssertEqual(model.draft.text, "Again")
        let sent = await host.writes.filter { $0.path == "/api/say" }
        XCTAssertEqual(sent.map { $0.body["text"] }, ["Hello", "Hello", "Again"])
        XCTAssertEqual(sent[0].delivery, sent[1].delivery)
    }

    func testLiveActivityReadsAsASentenceInTheOwnersLanguage() throws {
        func state(_ live: String, thread: Bool) throws -> AppState {
            let host = #"{"now":121000,"teams":[{"id":"p","name":"Atlas","launched":true,"lead_busy":true,"thread":\#(thread),"live":\#(live)}]}"#
            var state = AppState()
            state.snapshot = try Response.decode(JarvisState.self, status: 200, body: Data(host.utf8))
            return state
        }
        let tests = #"{"kind":"test","key":"Running tests","text":"Astrid kör tester","short":"Kör tester","member":"Astrid","started_at":1000,"updated_at":120000}"#
        let file = #"{"kind":"read","key":"Reading {object}","object":"{name}.rs","member":"lead","started_at":1000,"updated_at":1000,"steps_more":true}"#
        let newer = #"{"kind":"fly","key":"Flying","text":"Astrid flyger","short":"Flyger","member":"Astrid","updated_at":120000}"#
        let en = Words("en"), sv = Words("sv"), chat = ChatID.team("p")
        let thread = try state(tests, thread: true), project = try state(tests, thread: false)
        XCTAssertEqual(en.live(chat, in: thread.current), "Anton is running tests · 2 min")
        XCTAssertEqual(sv.live(chat, in: thread.current), "Anton kör tester · 2 min")
        XCTAssertEqual(en.live(chat, in: project.current), "Astrid is running tests · 2 min")
        XCTAssertEqual(en.preview(try XCTUnwrap(thread.rows.last)), "Running tests")
        XCTAssertEqual(en.preview(try XCTUnwrap(project.rows.last)), "Astrid is running tests")
        XCTAssertEqual(en.live(chat, in: try state(file, thread: false).current), "Lead is reading {name}.rs · 2 min+ · Nothing new for 2 min")
        XCTAssertEqual(en.live(chat, in: try state(newer, thread: false).current), "Astrid flyger", "the host's text covers new steps")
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
