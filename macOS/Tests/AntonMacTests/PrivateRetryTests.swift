import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

private actor PrivateRetryHost: HostTransport {
    private(set) var writes: [URLRequest] = []
    private var team = "home"
    private var interrupted = true
    private var at: Int64 = 1200
    private var threadStatus = 200
    private let message = #"{"id":"q","from":"user","to":"Anton","text":"Check the draft","at":30}"#
    private var empty = false
    private var listed = true
    private var identified = true

    func mainChat(listed: Bool, identified: Bool) {
        self.listed = listed
        self.identified = identified
    }

    func present(_ team: String, interrupted: Bool = true, at: Int64 = 1200) {
        self.team = team
        self.interrupted = interrupted
        self.at = at
    }
    func thread(status: Int = 200, empty: Bool = false) {
        threadStatus = status
        self.empty = empty
    }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        switch request.url?.path {
        case "/api/state":
            let home = listed ? #"{"id":"home","jarvis":true},"# : ""
            let row = identified ? message : #"{"from":"user","text":"Cached text","at":30}"#
            let snapshot = """
            {"jarvis_team":"home","jarvis":[\(row)],"teams":[
              \(home){"id":"thread","thread":true}],
             "needs":[{"kind":"fix","team":"\(team)","member":"m","at":\(at),"interrupted":\(interrupted)}]}
            """
            return (200, Data(snapshot.utf8))
        case "/api/team":
            let detail = #"{"id":"thread","messages":[\#(empty ? "" : message)]}"#
            return (threadStatus, Data(detail.utf8))
        case "/api/history":
            return (200, Data(#"{"team":"home","messages":[\#(message)]}"#.utf8))
        case "/api/retry":
            writes.append(request)
            return (200, Data(#"{"ok":true}"#.utf8))
        default: return (404, Data())
        }
    }
}

final class PrivateRetryTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)

    @MainActor
    func testMainRetryRequiresAListedChatWithAHostMessageID() async throws {
        let host = PrivateRetryHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let prior = try XCTUnwrap(model.directInterruption)
        for listed in [true, false] {
            await host.mainChat(listed: listed, identified: !listed)
            await model.refresh()
            XCTAssertFalse(model.lines.isEmpty)
            XCTAssertNil(model.directInterruption)
            await model.retry(prior)
        }
        let writes = await host.writes
        XCTAssertTrue(writes.isEmpty)
    }

    @MainActor
    func testRenewedPairingMustFetchThreadBeforeReusingItsMessagesForReview() async throws {
        let host = PrivateRetryHost()
        await host.present("thread")
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("thread"))
        let original = try XCTUnwrap(model.directInterruption)
        await host.thread(status: 401)
        await model.refresh()
        XCTAssertNotNil(model.refusal)
        await host.thread()
        await model.pair("https://pc.example.test/?k=" + String(repeating: "b", count: 64))
        XCTAssertTrue(model.online)
        XCTAssertEqual(model.chat, .team("thread"))
        XCTAssertNil(model.directInterruption, "Only the dashboard arrived with the new pairing")
        await model.refresh()
        let renewed = try XCTUnwrap(model.directInterruption)
        XCTAssertNotEqual(original, renewed)
        await model.retry(original)
        let writes = await host.writes
        XCTAssertTrue(writes.isEmpty)
    }

    @MainActor
    func testListAndHistoryCannotResumeTheMainChatEvenAfterAnOrdinaryFailure() async throws {
        let host = PrivateRetryHost()
        await host.present("home", interrupted: false)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let ordinary = try XCTUnwrap(model.directInterruption)
        XCTAssertFalse(ordinary.requiresOpenChat)
        await host.present("home")
        await model.refresh()
        let need = try XCTUnwrap(model.state.urgentNeeds.first)
        let list = try XCTUnwrap(model.listedInterruption(for: need))
        XCTAssertTrue(list.requiresOpenChat)
        XCTAssertNotNil(list.reviewMessage)
        await model.retryListed(ordinary)
        await model.retryListed(list)
        await model.retry(list)
        let direct = try XCTUnwrap(model.directInterruption)
        await model.retryListed(direct)
        await model.earlier()
        XCTAssertTrue(model.readingHistory)
        XCTAssertNil(model.directInterruption)
        await model.retry(direct)
        model.showLatest()
        let blocked = await host.writes
        XCTAssertTrue(blocked.isEmpty)
        let current = try XCTUnwrap(model.directInterruption)
        await model.retry(current)
        let writes = await host.writes
        XCTAssertEqual(writes.count, 1)
        XCTAssertNil(model.directInterruption)
    }

    @MainActor
    func testThreadRequiresLoadedMessagesAndItsOwnCurrentPairingAndTimestamp() async throws {
        let host = PrivateRetryHost()
        await host.present("thread")
        await host.thread(empty: true)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertNil(model.directInterruption)
        await model.open(.team("thread"))
        XCTAssertNil(model.directInterruption)
        await host.thread()
        await model.refresh()
        let original = try XCTUnwrap(model.directInterruption)
        await host.thread(status: 500)
        await model.refresh()
        XCTAssertFalse(model.lines.isEmpty, "A failed refresh leaves the previous messages visible")
        XCTAssertNil(model.directInterruption)
        await model.retry(original)
        await host.thread()
        await host.present("thread", at: 1300)
        await model.refresh()
        await model.retry(original)
        let beforeSwitch = try XCTUnwrap(model.directInterruption)
        await model.open(.jarvis)
        await model.retry(beforeSwitch)
        model.disconnect()
        await model.pair(link.replacingOccurrences(of: "pc.", with: "second."))
        await model.open(.team("thread"))
        await model.retry(beforeSwitch)
        let blocked = await host.writes
        XCTAssertTrue(blocked.isEmpty)
        let current = try XCTUnwrap(model.directInterruption)
        await model.retry(current)
        let writes = await host.writes
        XCTAssertEqual(writes.count, 1)
        let request = try XCTUnwrap(writes.first)
        XCTAssertEqual(request.url?.host, "second.example.test")
        struct Retry: Decodable { let member: String; let at: Int64; let paused: Bool? }
        let body = try JSONDecoder().decode(Retry.self, from: XCTUnwrap(request.httpBody))
        XCTAssertEqual(body.member, "m")
        XCTAssertEqual(body.at, 1300)
        XCTAssertNil(body.paused)
    }
}
