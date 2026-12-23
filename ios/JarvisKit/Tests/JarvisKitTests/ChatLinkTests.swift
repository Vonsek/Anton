import XCTest
@testable import JarvisKit

final class ChatLinkTests: XCTestCase {
    private let id = "anton-direct-1a2b3c4d5e6f"

    private func link(_ address: String) -> ChatLink? { URL(string: address).flatMap { ChatLink($0) } }

    /// The same addresses as in the host's own test, threads/links.rs.
    func testOnlyAddressesOfConversationsAreLinks() {
        XCTAssertEqual(link("#" + id)?.team, id)
        XCTAssertNil(link("#" + id)?.message)
        XCTAssertEqual(link("#\(id)/result-9")?.message, "result-9")
        XCTAssertEqual(link("#anton-direct")?.team, "anton-direct")
        XCTAssertEqual(link("#0a1b2c3d4e5f")?.team, "0a1b2c3d4e5f")
        XCTAssertEqual(link("#" + id)?.isThread, true)
        XCTAssertEqual(link("#anton-direct")?.isThread, false)
        for other in ["", "#", "#install", "https://a.example/#anton-direct", "#anton-directory", "#anton-direct/",
                      "#anton-direct/a%20b", "#anton-direct-%C3%A5", "#../x", "#" + id + String(repeating: "a", count: 400)] {
            XCTAssertNil(link(other), other)
        }
    }

    func testTheAppsOwnAddressReadsBackAsTheSameLink() throws {
        for address in ["#" + id, "#\(id)/brief-1", "#0a1b2c3d4e5f"] {
            let written = try XCTUnwrap(link(address))
            XCTAssertNotNil(written.url.scheme, "a text only sends whole addresses on")
            XCTAssertEqual(ChatLink(written.url), written)
        }
    }

    func testAnAnswerShowsTheTitleAndKeepsLinksToWebPages() throws {
        let text = "Started **[Fix the map](#\(id))** and [Rome](#\(id)/brief-1). `[not](#\(id))`, [web](https://a.example/x) and [title](#install)."
        let shown = MessageBlock.inline(text)
        XCTAssertEqual(String(shown.characters), "Started Fix the map and Rome. [not](#\(id)), web and title.")
        let addresses = shown.runs[\.link].compactMap { $0.0 }
        XCTAssertEqual(addresses.map { ChatLink($0)?.team }, [id, id, nil])
        XCTAssertEqual(addresses[2].absoluteString, "https://a.example/x")

        let found = MessageBlock.links(in: "## See [Fix `app.js`](#\(id))\n- [Rome](#\(id)/brief-1)\n```\n[code](#\(id))\n```")
        XCTAssertEqual(found.map(\.title), ["Fix app.js", "Rome"], "code inside a title does not split the link")
        XCTAssertEqual(found.map(\.link.message), [nil, "brief-1"])
    }

    func testOnlyWebPagesOpenOutsideTheApp() throws {
        for address in ["https://a.example/x", "http://a.example", "HTTPS://a.example:8443/?q=1#top"] {
            XCTAssertTrue(ChatLink.isWebPage(try XCTUnwrap(URL(string: address))), address)
        }
        for address in ["file:///Applications/Notes.app", "smb://a.example/share", "x-apple.systempreferences:", "shortcuts://run",
                        "tel:123", "mailto:a@b.example", "javascript:alert(1)", "https:///x", "https://a.example@b.example/", "readme.md", "#install"] {
            XCTAssertFalse(ChatLink.isWebPage(try XCTUnwrap(URL(string: address))), address)
            let shown = MessageBlock.inline("See [the page](\(address)).")
            XCTAssertEqual(String(shown.characters), "See the page.")
            XCTAssertTrue(shown.runs.allSatisfy { $0.link == nil }, address)
        }
    }

    func testTheLinkedTextIsOnlyForShowing() throws {
        let row = #"{"id":"2","from":"Anton","to":"user","text":"See Rome.","linked":"See [Rome](#\#(id)).","at":2}"#
        let own = #"{"id":"1","from":"user","to":"lead","text":"Hello","linked":"[Hello](#\#(id))","at":1}"#
        let json = #"{"jarvis_team":"home","archived":["\#(id)"],"teams":[],"jarvis":[\#(own),\#(row)]}"#
        let state = try Response.decode(JarvisState.self, status: 200, body: Data(json.utf8))
        XCTAssertEqual(state.archived, [id])
        let lines = Present.lines(for: .jarvis, state: state, detail: nil)
        XCTAssertEqual(lines.map(\.text), ["Hello", "See Rome."])
        XCTAssertEqual(lines.map(\.shown), ["Hello", "See [Rome](#\(id))."], "the owner's own text is never a link")

        let page = try Response.decode(HistoryPage.self, status: 200, body: Data(#"{"team":"home","messages":[\#(row)]}"#.utf8))
        XCTAssertEqual(try page.rows(for: .jarvis, hostTeam: "home", until: "2", lead: "lead").map(\.shown), ["See [Rome](#\(id))."])
    }

    func testAnOlderHostSendsNeitherField() throws {
        let state = try Fixture.state()
        XCTAssertNil(state.archived)
        let lines = Present.lines(for: .jarvis, state: state, detail: nil)
        XCTAssertFalse(lines.isEmpty)
        XCTAssertEqual(lines.map(\.shown), lines.map(\.text))
    }
}
