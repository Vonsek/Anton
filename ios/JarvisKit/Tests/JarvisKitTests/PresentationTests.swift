import XCTest
@testable import JarvisKit

final class PresentationTests: XCTestCase {
    func testChatListPutsJarvisFirstThenTheTeams() throws {
        let rows = Present.chatRows(try Fixture.state())
        XCTAssertEqual(rows.map(\.name), ["Anton", "spelet", "webbsidan"], "the Anton team is not listed twice")
        XCTAssertEqual(rows[0].id, .jarvis)
        XCTAssertTrue(rows[0].isJarvis)
        XCTAssertNil(rows[0].status)
    }

    func testJarvisRowShowsThinkingAndUnread() throws {
        let j = Present.chatRows(try Fixture.state())[0]
        XCTAssertTrue(j.busy)
        XCTAssertEqual(j.unread, 1)
        XCTAssertEqual(j.last?.at, 1_765_899_000_000)
    }

    func testTeamRowCarriesTheLastLineAndActivity() throws {
        let t = Present.chatRows(try Fixture.state())[1]
        XCTAssertEqual(t.id, .team("a1b2c3d4e5f6"))
        XCTAssertEqual(t.last?.text, "Klart med kartan.\nVägarna är bredare nu.")
        XCTAssertEqual(t.activity, "Kör cargo test")
        XCTAssertEqual(t.unread, 2)
        XCTAssertEqual(t.status, "waiting")
        XCTAssertFalse(t.busy)
    }

    func testStoppedTeamWithoutMessages() throws {
        let t = Present.chatRows(try Fixture.state())[2]
        XCTAssertEqual(t.status, "off")
        XCTAssertNil(t.last)
    }

    func testEmptyStateStillShowsJarvis() throws {
        let rows = Present.chatRows(try Fixture.state("state-empty"))
        XCTAssertEqual(rows.count, 1)
        XCTAssertNil(rows[0].last)
        XCTAssertEqual(rows[0].unread, 0)
    }

    func testOnlyApprovalsAndStoppedAgentsAreUrgent() throws {
        XCTAssertEqual(Present.urgentNeeds(try Fixture.state()).map(\.kind), [.approve, .fix])
        XCTAssertTrue(Present.urgentNeeds(try Fixture.state("state-future")).isEmpty)
    }

    func testTeamThreadShowsOnlyTheOwnersChatWithTheLead() throws {
        let lines = Present.lines(for: .team("a1b2c3d4e5f6"), state: try Fixture.state(), detail: try Fixture.team())
        XCTAssertEqual(lines.map(\.text), ["Gör vägarna bredare", "Klart med kartan.\nVägarna är bredare nu."])
        XCTAssertEqual(lines.map(\.sender), ["Du", "Lead"])
        XCTAssertEqual(lines.map(\.isMine), [true, false])
    }

    func testTeamThreadIsEmptyUntilItsOwnDetailArrives() throws {
        XCTAssertTrue(Present.lines(for: .team("other"), state: nil, detail: try Fixture.team()).isEmpty)
    }

    func testJarvisThreadNamesTheLeadJarvis() throws {
        let lines = Present.lines(for: .jarvis, state: try Fixture.state(), detail: nil)
        XCTAssertEqual(lines.map(\.sender), ["Du", "Anton", "Du"])
    }

    func testLineIDsAreUniqueEvenForTheSameMillisecond() {
        var s = try! Fixture.state("state-empty")
        s.jarvis = [ChatLine(from: "user", to: "lead", text: "a", at: 5), ChatLine(from: "user", to: "lead", text: "b", at: 5)]
        let ids = Present.lines(for: .jarvis, state: s, detail: nil).map(\.id)
        XCTAssertEqual(Set(ids).count, 2)
    }

    func testHeaderState() throws {
        let s = try Fixture.state()
        XCTAssertTrue(Present.isStopped(.team("112233445566"), state: s))
        XCTAssertFalse(Present.isStopped(.jarvis, state: s))
        XCTAssertTrue(Present.isBusy(.jarvis, state: s))
        XCTAssertEqual(Present.title(for: .team("a1b2c3d4e5f6"), state: s, detail: nil), "spelet")
    }

    func testInitials() {
        XCTAssertEqual(Present.initials("spelet"), "SP")
        XCTAssertEqual(Present.initials("ö-team"), "ÖT")
        XCTAssertEqual(Present.initials("!!"), "?")
    }
}
