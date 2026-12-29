import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

private struct DuplicateMapHost: HostTransport {
    func load(_ request: URLRequest) async throws -> (Int, Data) {
        guard request.url?.path == "/api/state" else { return (404, Data()) }
        let json = """
        {"jarvis_team":"home","teams":[{"id":"home","jarvis":true}],"jarvis":[
          {"id":"same","from":"Anton","to":"user","text":"Earlier","at":10},
          {"id":"same","from":"user","to":"Anton","text":"Coffee","at":40,
           "saved":[{"id":"n","text":"Coffee","removed":false,"map_source":true}]}]}
        """
        return (200, Data(json.utf8))
    }
}

private struct MapSearchHost: HostTransport {
    let fixture: FixtureHost

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        guard request.url?.path == "/api/search" else { return try await fixture.load(request) }
        return (200, Data(#"{"hits":[{"id":"l1","team":"jarvis","text":"Hello","at":55}]}"#.utf8))
    }
}

final class MemoryMapTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)

    @MainActor
    func testAccessRefusalEndsTheMapVisitButBusyKeepsItWithoutChangingTheKey() async throws {
        for status in [503, 401, 403] {
            let host = FixtureHost()
            let model = Workspace(vault: MemoryVault(), transport: MapSearchHost(fixture: host))
            await model.pair(link)
            await model.searchConversations("Hello")
            let match = try XCTUnwrap(model.searchHits.first)
            model.draft.text = "Unsent"
            let connection = model.connectionID
            let visit = model.mapVisit
            let node = try XCTUnwrap(model.memoryMap(for: visit)?.page().selected)
            XCTAssertTrue(model.openMapSource(node, from: visit))
            let jump = try XCTUnwrap(model.mapJump)
            await host.respond(with: status)
            await model.refresh()
            XCTAssertNil(model.memoryMap(for: visit))
            XCTAssertNil(model.mapLine(for: jump))
            if status == 503 {
                XCTAssertNil(model.refusal)
                XCTAssertEqual(model.mapVisit, visit)
                XCTAssertEqual(model.searchHits, [match])
                XCTAssertEqual(model.mapJump, jump)
            } else {
                XCTAssertNotNil(model.refusal)
                XCTAssertNotEqual(model.mapVisit, visit)
                XCTAssertTrue(model.searchHits.isEmpty)
                XCTAssertNil(model.mapJump)
            }
            await host.respond(with: 200)
            await model.refresh()
            XCTAssertEqual(model.connectionID, connection)
            XCTAssertTrue(model.online)
            XCTAssertEqual(model.chat, .jarvis)
            XCTAssertEqual(model.draft.text, "Unsent")
            XCTAssertEqual(model.memoryMap(for: model.mapVisit)?.page().selected, node)
            if status == 503 {
                XCTAssertEqual(model.memoryMap(for: visit)?.page(selected: node.id).selected, node)
                XCTAssertEqual(model.mapLine(for: jump), "l1")
            } else {
                XCTAssertNil(model.memoryMap(for: visit))
                XCTAssertNil(model.mapLine(for: jump))
                XCTAssertFalse(model.openMapSource(node, from: visit))
                XCTAssertTrue(model.openMapSource(node, from: model.mapVisit))
            }
        }
    }

    @MainActor
    func testDuplicateIDsUseTheSameLastRowForNotesSenderAndTimeButCannotScroll() async throws {
        let model = Workspace(vault: MemoryVault(), transport: DuplicateMapHost())
        await model.pair(link)
        let visit = model.mapVisit
        let page = try XCTUnwrap(model.memoryMap(for: visit)?.page())
        XCTAssertEqual(page.nodes.count, 1)
        let node = try XCTUnwrap(page.selected)
        XCTAssertEqual(node.notes.map(\.text), ["Coffee"])
        let line = try XCTUnwrap(model.mapCardLine(for: node, in: visit))
        XCTAssertTrue(line.isMine)
        XCTAssertEqual(line.at, 40)
        XCTAssertFalse(model.openMapSource(node, from: visit))
        XCTAssertNil(model.mapJump)
    }

    @MainActor
    func testJumpIsLocalAndCannotFollowTheReaderAcrossVisits() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let visit = model.mapVisit
        let source = try XCTUnwrap(model.memoryMap(for: visit)?.page().selected)
        model.draft.text = "Unsent"
        let count = await host.requests.count
        XCTAssertTrue(model.openMapSource(source, from: visit))
        let jump = try XCTUnwrap(model.mapJump)
        XCTAssertEqual(model.mapLine(for: jump), "l1")
        XCTAssertTrue(model.openMapSource(source, from: visit))
        XCTAssertNotEqual(model.mapJump, jump)
        let latest = try XCTUnwrap(model.mapJump)
        XCTAssertNil(model.mapLine(for: jump))
        XCTAssertEqual(model.mapLine(for: latest), "l1")
        XCTAssertEqual(model.draft.text, "Unsent")
        let after = await host.requests.count
        XCTAssertEqual(count, after)
        await model.open(.team("p"))
        XCTAssertNil(model.mapLine(for: jump))
        XCTAssertNil(model.mapLine(for: latest))
        XCTAssertFalse(model.openMapSource(source, from: model.mapVisit))
        await model.open(.jarvis)
        XCTAssertNil(model.memoryMap(for: visit))
        XCTAssertFalse(model.openMapSource(source, from: visit))
        XCTAssertNil(model.mapLine(for: jump))
        XCTAssertNil(model.mapLine(for: latest))
    }

    @MainActor
    func testMapWaitsForLiveRowsAndRejectsAnEvictedSourceRatherThanOpeningTheNewest() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let visit = model.mapVisit
        let source = try XCTUnwrap(model.memoryMap(for: visit)?.page().selected)
        await host.respond(with: 503)
        await model.refresh()
        XCTAssertNil(model.memoryMap(for: visit))
        XCTAssertFalse(model.openMapSource(source, from: visit))
        await host.respond(with: 200)
        await model.refresh()
        XCTAssertEqual(model.memoryMap(for: visit)?.page(selected: source.id).selected, source)
        await host.sendHistory(#"{"team":"home","messages":[{"id":"a","from":"lead","to":"user","text":"Earlier","at":50},{"id":"l1","from":"user","text":"Hello","at":55}]}"#)
        await model.earlier()
        XCTAssertTrue(model.readingHistory)
        XCTAssertNil(model.memoryMap(for: visit))
        model.showLatest()
        await host.acknowledgeWithMessageID()
        await model.refresh()
        XCTAssertEqual(model.memoryMap(for: visit)?.page().selected?.id.messageID, "other")
        XCTAssertFalse(model.openMapSource(source, from: visit))
        XCTAssertNil(model.mapJump)
    }

    @MainActor
    func testRekeyNeedsTheNewDetailEvenAtTheSameAddress() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        let old = model.mapVisit
        let source = try XCTUnwrap(model.memoryMap(for: old)?.page().selected)
        await host.projectResponds(with: 401)
        await model.refresh()
        await host.projectResponds(with: 200)
        await model.pair("https://pc.example.test/?k=" + String(repeating: "b", count: 64))
        XCTAssertNotEqual(model.mapVisit, old)
        XCTAssertNil(model.memoryMap(for: model.mapVisit))
        await model.refresh()
        XCTAssertFalse(model.openMapSource(source, from: old))
        let fresh = try XCTUnwrap(model.memoryMap(for: model.mapVisit)?.page().selected)
        XCTAssertTrue(model.openMapSource(fresh, from: model.mapVisit))
        XCTAssertEqual(model.mapLine(for: model.mapJump), "l2")
    }
}
