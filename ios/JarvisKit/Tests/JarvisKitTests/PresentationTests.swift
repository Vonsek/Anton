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
        XCTAssertEqual(j.preview, "Tänker…")
        XCTAssertEqual(j.unread, 1)
        XCTAssertEqual(j.time, 1_765_899_000_000)
    }

    func testTeamRowPreviewsTheLastLineOnOneLine() throws {
        let t = Present.chatRows(try Fixture.state())[1]
        XCTAssertEqual(t.id, .team("a1b2c3d4e5f6"))
        XCTAssertEqual(t.preview, "Klart med kartan. Vägarna är bredare nu.")
        XCTAssertEqual(t.unread, 2)
        XCTAssertEqual(t.status, "waiting")
        XCTAssertFalse(t.busy)
    }

    func testStoppedTeamWithoutMessages() throws {
        let t = Present.chatRows(try Fixture.state())[2]
        XCTAssertEqual(t.preview, "Avstängt")
        XCTAssertEqual(t.status, "off")
        XCTAssertNil(t.time)
    }

    func testOwnLinesArePrefixed() {
        XCTAssertEqual(Present.preview(busy: false, last: ChatLine(from: "user", text: "Hej", at: 1), fallback: "x"), "Du: Hej")
        XCTAssertEqual(Present.preview(busy: false, last: nil, fallback: "Lead"), "Lead")
    }

    func testEmptyStateStillShowsJarvis() throws {
        let rows = Present.chatRows(try Fixture.state("state-empty"))
        XCTAssertEqual(rows.count, 1)
        XCTAssertEqual(rows[0].preview, Present.jarvisSubtitle)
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

    func testHeaderStatusLine() throws {
        let s = try Fixture.state()
        XCTAssertEqual(Present.status(for: .jarvis, state: s), "Din assistent för alla trådar")
        XCTAssertEqual(Present.status(for: .team("a1b2c3d4e5f6"), state: s), "1 av 3 jobbar · Kör cargo test")
        XCTAssertEqual(Present.status(for: .team("112233445566"), state: s), "Avstängt")
        XCTAssertTrue(Present.isStopped(.team("112233445566"), state: s))
        XCTAssertFalse(Present.isStopped(.jarvis, state: s))
        XCTAssertTrue(Present.isBusy(.jarvis, state: s))
        XCTAssertEqual(Present.title(for: .team("a1b2c3d4e5f6"), state: s, detail: nil), "spelet")
    }

    func testRelativeTimeInSwedish() {
        let now: Int64 = 10_000_000_000
        XCTAssertEqual(Present.ago(now - 5_000, now: now), "nyss")
        XCTAssertEqual(Present.ago(now + 5_000, now: now), "nyss", "a PC clock slightly ahead is not negative time")
        XCTAssertEqual(Present.ago(now - 5 * 60_000, now: now), "5 min")
        XCTAssertEqual(Present.ago(now - 3 * 3_600_000, now: now), "3 h")
        XCTAssertEqual(Present.ago(now - 2 * 86_400_000, now: now), "2 d")
    }

    func testInitials() {
        XCTAssertEqual(Present.initials("spelet"), "SP")
        XCTAssertEqual(Present.initials("ö-team"), "ÖT")
        XCTAssertEqual(Present.initials("!!"), "?")
    }
}
