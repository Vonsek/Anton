import Foundation
import XCTest
@testable import JarvisKit

final class DesktopProjectTests: XCTestCase {
    func testRoadmapErrorIsNotReportedAsAnEmptyGoal() throws {
        let data = Data(#"{"id":"demo","roadmap":null,"roadmap_error":true}"#.utf8)
        let detail = try JarvisJSON.decoder.decode(TeamDetail.self, from: data)
        XCTAssertTrue(detail.roadmapError)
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
