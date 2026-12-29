import XCTest
@testable import JarvisKit

final class LiveTests: XCTestCase {
    private func decode<T: Decodable>(_ json: String) throws -> T {
        try Response.decode(T.self, status: 200, body: Data(json.utf8))
    }

    func testOnlyACompleteRequestCanBeAllowedFromAList() throws {
        let short: Permission = try decode(#"{"id":"1","detail":"cargo test","full":null}"#)
        XCTAssertFalse(short.needsOpening)
        let long: Permission = try decode(#"{"id":"2","detail":"cargo test a…","full":"cargo test a; rm b\\u202e"}"#)
        XCTAssertTrue(long.needsOpening)
        XCTAssertEqual(long.full, #"cargo test a; rm b\u202e"#, "the host's escapes are shown as they are")
        XCTAssertEqual(Permission.visible(long.full ?? ""), long.full)
        let older: Permission = try decode(#"{"id":"3","detail":"cargo test a…"}"#)
        XCTAssertTrue(older.needsOpening, "a cut heading is not the whole request")
        let olderShort: Permission = try decode(#"{"id":"4","detail":"cargo test"}"#)
        XCTAssertFalse(olderShort.needsOpening)
        let odd: Need = try decode(#"{"kind":"approve","perm":{"id":"5","detail":"cargo test","full":{"a":1}}}"#)
        XCTAssertNil(odd.permission, "an unreadable request is never offered as a short one")
    }

    func testHiddenCharactersAreVisibleInAShortRequest() {
        XCTAssertEqual(Permission.visible("a\u{202E}b\u{200B}\u{E0041}\u{7}\nc é 日"), "a\\u202eb\\u200b\\ue0041\\u0007\nc é 日")
    }

    func testARefusedCommandKeepsThePairingAndAFullQueueCanBeRepeated() {
        func problem(_ status: Int, _ body: String) -> JarvisError? {
            do { _ = try Response.check(status: status, body: Data(body.utf8)) } catch { return error as? JarvisError }
            return nil
        }
        XCTAssertEqual(problem(403, #"{"error":"Wrong address"}"#), .refused("Wrong address"))
        XCTAssertEqual(problem(403, "Off"), .switchedOff("Off"))
        XCTAssertEqual(problem(503, #"{"error":"Busy"}"#), .busy)
        XCTAssertEqual(problem(422, #"{"error":"Silence"}"#), .unheard, "nothing to try again with")
        let api = API(pairing: Fixture.pairing)
        XCTAssertTrue(Response.canRepeat(api.newThread(), after: 503))
        XCTAssertTrue(Response.canRepeat(api.say("Hi", to: .jarvis), after: 503))
        XCTAssertFalse(Response.canRepeat(api.say("Hi", to: .jarvis), after: 403))
        XCTAssertFalse(Response.canRepeat(api.decide(permission: "1", allow: true), after: 503), "the host cannot recognize it")
    }

    private func live(_ kind: String, waiting: Bool = false, extra: String = "") -> String {
        #"{"kind":"\#(kind)","key":"Running tests","member":"lead","waiting":\#(waiting),"started_at":1000,"updated_at":121000,"steps":2,"steps_more":false\#(extra)}"#
    }

    func testLiveActivityFollowsTheHostClock() throws {
        let activity: LiveActivity = try decode(live("test", extra: #","recent":[{"kind":"read","key":"Reading {object}","object":"main.rs","text":"Läser main.rs","at":2000}]"#))
        XCTAssertEqual(activity.recent.first?.object, "main.rs")
        XCTAssertEqual(activity.elapsed(at: 121_000), "2 min")
        XCTAssertNil(activity.quiet(at: 180_000))
        XCTAssertEqual(activity.quiet(at: 181_000), "1 min")
        XCTAssertNil(activity.elapsed(at: 0))
        XCTAssertEqual(LiveActivity.span(3_900_000), "1 h 5 min")
        XCTAssertEqual(LiveActivity.span(-5), "0 s")
    }

    func testWaitingIsNotWorkAndOlderHostsAreUnchanged() throws {
        func team(_ live: String?) throws -> AppState {
            let field = live.map { #","live":\#($0)"# } ?? ""
            var state = AppState()
            state.snapshot = try decode(#"{"jarvis_team":"home","teams":[{"id":"home","jarvis":true,"lead_busy":true,"working":1,"activity":"Bash"\#(field)}]}"#)
            return state
        }
        let older = try team(nil)
        XCTAssertEqual(older.current, older.snapshot)
        XCTAssertEqual(older.rows.first?.busy, true)
        XCTAssertNil(older.rows.first?.live)
        let working = try team(live("test"))
        XCTAssertEqual(working.rows.first?.live?.kind, "test")
        let waiting = try team(live("waiting", waiting: true)).current?.jarvisSummary
        XCTAssertEqual(waiting?.isThinking, false)
        XCTAssertEqual(waiting?.working, 0)
        XCTAssertNil(waiting?.live)
        XCTAssertNil(waiting?.activity)
        XCTAssertNil(try team(#""later""#).snapshot?.jarvisSummary?.live, "an unknown shape is ignored")
    }
}
