import Foundation
import XCTest
@testable import JarvisKit

final class DesktopProjectTests: XCTestCase {
    func testRoadmapErrorIsNotReportedAsAnEmptyGoal() throws {
        let data = Data(#"{"id":"demo","roadmap":null,"roadmap_error":true}"#.utf8)
        let detail = try JarvisJSON.decoder.decode(TeamDetail.self, from: data)
        XCTAssertTrue(detail.roadmapError)
    }

    func testGoalCountsHostEvidenceIndependentlyAndRetainsMissingLinks() throws {
        let wire = """
        {"title":"Trial","done":2,"total":5,"milestones":[
          {"title":"First","acceptance":"Check","done":2,"tasks":[
            {"id":"a","team":"One","number":1,"title":"Prepare","status":"done","tested_revision":null,"running":false},
            {"id":"b","team":"Two","number":1,"title":"Test","status":"done","tested_revision":"test-a","running":false}]},
          {"title":"Next","acceptance":"Check","done":0,"tasks":[
            {"id":"c","team":"Two","number":2,"title":"Watch","status":"review","tested_revision":"test-b","running":true},
            {"id":"d","team":"One","number":2,"title":"Unknown","status":"missing","tested_revision":"stale","running":true},
            {"id":"e","team":"Two","number":3,"title":"Prepare","status":"in_progress","tested_revision":"  ","running":true}]}]}
        """
        let plan = try Response.decode(NamedRoadmap.self, status: 200, body: Data(wire.utf8))
        let progress = try XCTUnwrap(RoadmapProgress(plan))
        XCTAssertEqual(progress.done, 2)
        XCTAssertEqual(progress.total, 5)
        XCTAssertEqual(progress.tested, 2)
        XCTAssertEqual(progress.running, 1)
        XCTAssertEqual(progress.missing, 1)
        XCTAssertEqual(progress.stages.map(\.total), [2, 3])
        let rows = progress.stages.flatMap(\.items)
        XCTAssertEqual(rows.map(\.id), [.link("a"), .link("b"), .link("c"), .link("d"), .link("e")])
        XCTAssertEqual(rows.map(\.testedRevision), [nil, "test-a", "test-b", nil, nil])
        XCTAssertEqual(rows.map(\.running), [false, false, true, false, false])
    }

    func testGoalSupportsOlderLinksButRejectsConflictingCountsOrIdentities() throws {
        let wire = """
        {"title":"Trial","done":0,"total":2,"milestones":[
          {"title":"Build","acceptance":"Check","done":0,"tasks":[
            {"team":"A","number":1,"title":"Plan","status":"todo"},
            {"team":"B","number":1,"title":"Review","status":"review"}]}]}
        """
        func summary(_ payload: String) throws -> RoadmapProgress? {
            RoadmapProgress(try Response.decode(NamedRoadmap.self, status: 200, body: Data(payload.utf8)))
        }
        let old = try XCTUnwrap(summary(wire))
        XCTAssertEqual(old.stages.first?.items.map(\.id), [.position(0), .position(1)])
        XCTAssertEqual(old.tested, 0)
        XCTAssertEqual(old.running, 0)
        XCTAssertNil(try summary(wire.replacingOccurrences(of: #""team":"#, with: #""id":"same","team":"#)))
        XCTAssertNil(try summary(wire.replacingOccurrences(of: #""total":2"#, with: #""total":1"#)))
        XCTAssertNil(try summary(wire.replacingOccurrences(of: #""done":0"#, with: #""done":1"#)))
    }

    func testProjectFileIsScopedToItsDestination() throws {
        let link = "https://pc.example.test/?k=" + String(repeating: "d", count: 64)
        let api = API(pairing: try Pairing.desktopLink(address: link).get())
        let file = api.upload(Data([1, 2]), named: "a & b.png", to: .team("demo one"))
        XCTAssertEqual(file.url?.query, "team=demo%20one&name=a%20%26%20b.png")
    }
    func testStopTargetsOnlyTheRequestedMember() throws {
        let link = "https://pc.example.test/?k=" + String(repeating: "d", count: 64)
        let api = API(pairing: try Pairing.desktopLink(address: link).get())
        let request = api.interrupt(member: "worker")
        XCTAssertEqual(request.url?.path, "/api/interrupt")
        let bytes = try XCTUnwrap(request.httpBody)
        XCTAssertEqual(try JSONDecoder().decode([String:String].self, from: bytes), ["member":"worker"])
    }
}
