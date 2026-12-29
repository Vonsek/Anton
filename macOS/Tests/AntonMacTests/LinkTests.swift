import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

private let map = "anton-direct-1a2b3c", trip = "anton-direct-4d5e6f", old = "anton-direct-0d0d0d"

private actor LinkHost: HostTransport {
    private var threads = [map]
    private var archived: String? = #"["anton-direct-0d0d0d"]"#
    private var offline = false
    private var gate: CheckedContinuation<Void, Never>?
    private var delayed = false
    private(set) var paths = [String]()

    func start(_ thread: String) { threads.append(thread) }
    func remove(_ thread: String) { threads.removeAll { $0 == thread } }
    func emulateOlderHost() { archived = nil }
    func disconnect() { offline = true }
    func holdNextAnswer() { delayed = true }
    func release() { gate?.resume(); gate = nil }
    var waiting: Bool { gate != nil }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        paths.append(request.url?.path ?? "")
        if delayed {
            delayed = false
            await withCheckedContinuation { gate = $0 }
        }
        if offline { throw URLError(.notConnectedToInternet) }
        func value(_ name: String) -> String {
            URLComponents(url: request.url!, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == name }?.value ?? ""
        }
        switch request.url?.path {
        case "/api/state":
            let rows = threads.map { #",{"id":"\#($0)","name":"\#($0)","launched":true,"thread":true}"# }.joined()
            let list = archived.map { #""archived":\#($0),"# } ?? ""
            return (200, Data(#"{\#(list)"jarvis_team":"anton-direct","teams":[{"id":"anton-direct","jarvis":true,"thread":false}\#(rows)],"jarvis":[{"id":"a","from":"user","to":"Anton","text":"Hi","at":1},{"id":"b","from":"Anton","to":"user","text":"See the map.","linked":"See [the map](#anton-direct-1a2b3c).","at":2}]}"#.utf8))
        case "/api/team":
            return (200, Data(#"{"id":"\#(value("id"))","launched":true,"messages":[{"id":"brief-1","from":"@anton","to":"Anton","text":"Draw","at":3},{"id":"done","from":"Anton","to":"user","text":"Done","at":4}]}"#.utf8))
        case "/api/history" where value("until") == "gone":
            return (404, Data(#"{"error":"Message not found"}"#.utf8))
        case "/api/history":
            let from = value("until") == "b" ? "Anton" : "@anton", to = from == "Anton" ? "user" : "Anton"
            return (200, Data(#"{"team":"\#(value("team"))","messages":[{"id":"\#(value("until"))","from":"\#(from)","to":"\#(to)","text":"Draw","at":3}]}"#.utf8))
        default:
            return (200, Data(#"{"ok":true}"#.utf8))
        }
    }
}

final class LinkTests: XCTestCase {
    private func link(_ address: String) throws -> ChatLink { try XCTUnwrap(URL(string: "#" + address).flatMap { ChatLink($0) }) }

    @MainActor
    private func paired(_ host: LinkHost) async -> Workspace {
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair("https://pc.example.test/?k=" + String(repeating: "a", count: 64))
        XCTAssertTrue(model.paired)
        return model
    }

    @MainActor
    func testALinkOpensItsThreadAndBackReturnsToTheMessage() async throws {
        let model = await paired(LinkHost())
        XCTAssertEqual(model.lines.last?.shown, "See [the map](#anton-direct-1a2b3c).")
        XCTAssertEqual(model.lines.last?.text, "See the map.")
        await model.follow(try link(map), from: "b")
        XCTAssertEqual(model.chat, .team(map))
        XCTAssertFalse(model.readingHistory)
        XCTAssertEqual(model.trail.map(\.chat), [.jarvis])
        XCTAssertNil(model.returnLine)

        await model.goBack()
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertEqual(model.returnLine, "b", "the reader comes back to the link")
        XCTAssertTrue(model.trail.isEmpty)
        await model.goBack()
        XCTAssertEqual(model.chat, .jarvis)

        await model.follow(try link(map), from: nil)
        await model.goBack()
        XCTAssertNil(model.returnLine, "from the end of a chat, Back shows its newest message")
    }

    @MainActor
    func testLateTranscriptionCannotFollowTheOwnerToAnotherChatOrVisit() async throws {
        let host = LinkHost(), model = await paired(host)
        model.draft.text = "Private draft"
        let home = try XCTUnwrap(model.transcriptionDestination(for: .jarvis))
        await model.open(.team(map))
        XCTAssertNil(model.transcriptionDestination(for: .jarvis))
        let thread = try XCTUnwrap(model.transcriptionDestination(for: .team(map)))
        model.draft.text = "New typing"
        XCTAssertNotEqual(model.transcriptionDestination(for: .team(map)), thread)
        await model.open(.jarvis)
        XCTAssertNil(model.transcriptionDestination(for: .team(map)))
        XCTAssertNotEqual(model.transcriptionDestination(for: .jarvis), home)
        XCTAssertEqual(model.draft.text, "Private draft")
        XCTAssertNotNil(model.transcriptionDestination(for: .team(old)), "Known archives still have an explicit retry")
        await host.disconnect()
        await model.refresh()
        XCTAssertTrue(model.online)
        XCTAssertNil(model.transcriptionDestination(for: .jarvis))
    }

    @MainActor
    func testMissingVoiceIsVisibleSeparatelyOnlyWithFreshThreadAndArchiveLists() async {
        let host = LinkHost(), model = await paired(host)
        let thread = ChatID.team(map)
        model.draft.text = "Private draft"
        XCTAssertEqual(model.recordingRow(for: thread), thread)
        await host.remove(map)
        await model.refresh()
        XCTAssertTrue(model.missingRecordingSource(thread))
        XCTAssertEqual(model.recordingRow(for: thread), .jarvis)
        XCTAssertEqual(model.place(for: thread), thread, "Listing audio does not move its transcript")
        XCTAssertNil(model.transcriptionDestination(for: thread))
        XCTAssertFalse(model.missingRecordingSource(.team(old)))
        XCTAssertEqual(model.recordingRow(for: .team(old)), .jarvis)
        XCTAssertNotNil(model.transcriptionDestination(for: .team(old)))
        XCTAssertEqual(model.draft.text, "Private draft")
        await host.start(map)
        await model.refresh()
        XCTAssertEqual(model.recordingRow(for: thread), thread)
        await host.remove(map)
        await model.refresh()
        await host.disconnect()
        await model.refresh()
        XCTAssertFalse(model.missingRecordingSource(thread))
        XCTAssertEqual(model.recordingRow(for: thread), thread)
        let legacy = LinkHost()
        await legacy.emulateOlderHost()
        let older = await paired(legacy)
        XCTAssertFalse(older.missingRecordingSource(.team(trip)))
        XCTAssertEqual(older.recordingRow(for: .team(trip)), .team(trip))
    }

    @MainActor
    func testWhatWasSaidForAnArchivedThreadWaitsInTheMainChat() async throws {
        let host = LinkHost(), model = await paired(host)
        await model.dictate("Call the garage", into: .team(old))
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertEqual(model.draft.text, "Call the garage", "the owner chooses where it goes")
        await model.dictate("Buy a map", into: .team(map))
        XCTAssertEqual(model.draft.text, "Call the garage")
        let paths = await host.paths
        XCTAssertFalse(paths.contains("/api/say"), "nothing is sent by itself")
    }

    @MainActor
    func testEveryLinkIsOneStepAndAnotherWayToAChatEndsThem() async throws {
        let model = await paired(LinkHost())
        await model.follow(try link(map), from: nil)
        await model.follow(try link(map), from: nil)
        XCTAssertEqual(model.trail.map(\.chat), [.jarvis], "a link to the same chat is not a step")
        await model.follow(try link("anton-direct"), from: "done")
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertEqual(model.trail.map(\.chat), [.jarvis, .team(map)])
        XCTAssertTrue(model.leadsBack(1, to: .team(map)))
        XCTAssertTrue(model.leadsBack(2, to: .jarvis))
        XCTAssertFalse(model.leadsBack(1, to: .jarvis))
        XCTAssertFalse(model.leadsBack(0, to: .jarvis))
        XCTAssertFalse(model.leadsBack(3, to: .jarvis))
        await model.goBack()
        XCTAssertEqual(model.returnLine, "done")
        await model.follow(try link("anton-direct"), from: nil)
        await model.goBack(2)
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertTrue(model.trail.isEmpty)

        await model.follow(try link(map), from: nil)
        await model.open(.jarvis)
        XCTAssertTrue(model.trail.isEmpty)
        await model.follow(try link(map), from: nil)
        await model.archiveThread(map)
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertTrue(model.trail.isEmpty)
    }

    @MainActor
    func testALinkToAMessageShowsThatMessageAndBackRestoresAnEarlierPage() async throws {
        let model = await paired(LinkHost())
        await model.follow(try link("anton-direct/b"), from: nil)
        XCTAssertEqual(model.pageID, "b")
        XCTAssertTrue(model.trail.isEmpty)
        await model.follow(try link(map + "/brief-1"), from: "b")
        XCTAssertEqual(model.chat, .team(map))
        XCTAssertEqual(model.pageID, "brief-1")
        XCTAssertEqual(model.lines.map(\.id), ["brief-1"])
        XCTAssertFalse(model.state.isLoading(model.chat))
        await model.goBack()
        XCTAssertEqual(model.pageID, "b")
        XCTAssertEqual(model.returnLine, "b")
        model.showLatest()
        XCTAssertNil(model.returnLine)

        await model.follow(try link(map + "/gone"), from: nil)
        XCTAssertEqual(model.chat, .team(map), "a missing message still leads to its chat")
        XCTAssertFalse(model.readingHistory)
        XCTAssertNil(model.alert)
    }

    @MainActor
    func testAThreadThatJustStartedIsFetchedFirst() async throws {
        let host = LinkHost()
        let model = await paired(host)
        await host.start(trip)
        await model.follow(try link(trip), from: nil)
        XCTAssertEqual(model.chat, .team(trip))
        XCTAssertNil(model.alert)
    }

    @MainActor
    func testALinkThatLeadsNowhereSaysWhyAndStays() async throws {
        let host = LinkHost()
        let model = await paired(host)
        for (address, reason) in [(old, "The thread is archived"), ("anton-direct-7c7c7c", "The conversation no longer exists"),
                                  ("0a1b2c3d4e5f", "The project is no longer available.")] {
            await model.follow(try link(address), from: "b")
            XCTAssertEqual(model.alert, reason)
            XCTAssertTrue(Words("sv").knows(reason), reason)
            XCTAssertEqual(model.chat, .jarvis)
            XCTAssertTrue(model.trail.isEmpty)
        }
        await host.emulateOlderHost()
        await model.follow(try link(old), from: nil)
        XCTAssertEqual(model.alert, "Unavailable", "an older host does not say what is archived")
        await host.disconnect()
        await model.follow(try link(old), from: nil)
        XCTAssertEqual(model.alert, "Offline")
        XCTAssertEqual(model.chat, .jarvis)
    }

    @MainActor
    func testLeavingWhileALinkOpensKeepsTheOwnersChoice() async throws {
        let host = LinkHost()
        let model = await paired(host)
        await host.holdNextAnswer()
        let address = try link(map + "/brief-1")
        let opening = Task { await model.follow(address, from: nil) }
        while await !host.waiting { await Task.yield() }
        model.leaveTrail()
        await host.release()
        await opening.value
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertTrue(model.trail.isEmpty)
        XCTAssertFalse(model.readingHistory)
    }

    @MainActor
    func testBackToAThreadThatIsGoneEndsInTheMainChat() async throws {
        let host = LinkHost()
        await host.start(trip)
        let model = await paired(host)
        await model.open(.team(trip))
        await model.follow(try link(map), from: nil)
        await host.remove(trip)
        await model.goBack()
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertEqual(model.alert, "The thread is archived")
        XCTAssertTrue(model.trail.isEmpty)
    }
}
