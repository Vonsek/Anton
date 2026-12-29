import XCTest
@testable import JarvisKit

final class AttentionTests: XCTestCase {
    private func snapshot(_ needs: String) throws -> JarvisState {
        try Response.decode(JarvisState.self, status: 200, body: Data("{\"needs\":[\(needs)]}".utf8))
    }

    func testEachNeedIsAnnouncedOnceAndANewReplyAgain() throws {
        var ledger = AttentionLedger()
        let first = #"{"kind":"reply","team":"home-a","at":1}"#
        XCTAssertEqual(ledger.take(try snapshot(first)).map(\.team), ["home-a"])
        XCTAssertTrue(ledger.take(try snapshot(first)).isEmpty)
        XCTAssertEqual(ledger.take(try snapshot(#"{"kind":"reply","team":"home-a","at":2}"#)).count, 1)
    }

    func testWhatWasOnScreenIsNotAnnouncedLater() throws {
        var ledger = AttentionLedger()
        let approval = #"{"kind":"approve","at":5,"perm":{"id":"p1","team":"home"}}"#
        ledger.see(try snapshot(approval))
        XCTAssertTrue(ledger.take(try snapshot(approval)).isEmpty)
        XCTAssertTrue(ledger.take(try snapshot(#"{"kind":"future","at":6}"#)).isEmpty)
        let saved = try JSONDecoder().decode(AttentionLedger.self, from: JSONEncoder().encode(ledger))
        XCTAssertEqual(saved, ledger)
    }

    func testANotificationOpensItsConversationOnce() {
        var route = AssistantShortcut()
        var path: [ChatID] = []
        route.request(.team("home-a"))
        XCTAssertTrue(route.pending)
        XCTAssertTrue(route.consume(into: &path))
        XCTAssertEqual(path, [.team("home-a")])
        XCTAssertFalse(route.consume(into: &path))
    }
}
