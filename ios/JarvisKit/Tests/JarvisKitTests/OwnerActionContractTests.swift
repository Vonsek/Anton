import Foundation
import XCTest
@testable import JarvisKit

/// Synthetic Windows responses for the two actions the owner can take from a phone.
final class OwnerActionContractTests: XCTestCase {
    func testInterruptedIsIndependentOfTheErrorAndDefaultsOnlyForOlderHosts() throws {
        let json = #"""
        {"needs":[
          {"kind":"fix","member":"m","at":1},
          {"kind":"fix","member":"m","at":1,"interrupted":false},
          {"kind":"fix","member":"m","at":1,"interrupted":true},
          {"kind":"fix","member":"m","at":1,"interrupted":"invalid"}
        ]}
        """#
        let state = try JarvisJSON.decoder.decode(JarvisState.self, from: Data(json.utf8))
        XCTAssertEqual(state.needs.map(\.interrupted), [false, false, true, true])
    }

    func testOwnerPauseRequiresAttentionEvenWhenTheChatHasBeenRead() throws {
        let json = #"""
        {
          "teams":[{"id":"harbor","name":"Harbor","launched":true,"status":"paused","unread":0},
                   {"id":"lights","name":"Lights","launched":true,"status":"idle","unread":1}],
          "needs":[
            {"kind":"paused","team":"harbor","team_name":"Harbor","member":"worker",
             "member_name":"developer","detail":"Stoppad av dig","at":1766400150123},
            {"kind":"reply","team":"lights","from":"lead","detail":"Saved","count":1,"at":1766400150124}
          ]
        }
        """#
        let state = try Response.decode(JarvisState.self, status: 200, body: Data(json.utf8))
        let pause = try XCTUnwrap(state.needs.first)
        XCTAssertEqual(pause.kind.rawValue, "paused")
        XCTAssertEqual(pause.member, "worker")
        XCTAssertEqual(pause.at, 1_766_400_150_123)
        XCTAssertEqual(Present.urgentNeeds(state), [pause])
    }

    func testContinueTargetsTheDisplayedPauseAndNeverResumesAnErrorAsAPause() throws {
        struct Retry: Decodable {
            let member: String
            let at: Int64
            let paused: Bool?
        }
        let api = API(pairing: Fixture.pairing)
        for status in ["paused", "error"] {
            let json = #"{"id":"worker","name":"developer","status":"\#(status)","at":1766400150123}"#
            let member = try Response.decode(MemberInfo.self, status: 200, body: Data(json.utf8))
            let request = api.retry(member: member)
            XCTAssertEqual(request.httpMethod, "POST")
            XCTAssertEqual(request.url?.path, "/api/retry")
            let retry = try JSONDecoder().decode(Retry.self, from: XCTUnwrap(request.httpBody))
            XCTAssertEqual(retry.member, "worker")
            XCTAssertEqual(retry.at, 1_766_400_150_123)
            XCTAssertEqual(retry.paused == true, status == "paused")
        }
    }

    func testOpenChoicesSurviveDecodingInBothTheMainChatAndAThread() throws {
        // The host sends asks on each team summary, independently of unread text and needs.
        // Keep the rest of the poll identical so that only changed buttons can distinguish it.
        let question = #"""
        {"id":"a10000000001","question":"Vilket format vill du ha?","at":1766400150123,
         "recommended":true,"options":[{"label":"PDF","detail":"För utskrift."},{"label":"CSV","detail":""}]}
        """#
        func summary(_ ask: String, thread: Bool) throws -> TeamSummary {
            let id = thread ? "anton-direct-123456abcdef" : "anton-direct"
            let json = #"""
            {"teams":[{"id":"\#(id)","name":"Anton","launched":true,"status":"idle","unread":0,
                       "jarvis":\#(!thread),"thread":\#(thread),"asks":[\#(ask)]}],"needs":[]}
            """#
            let state = try Response.decode(JarvisState.self, status: 200, body: Data(json.utf8))
            return try XCTUnwrap(state.team(id))
        }
        let changes = [
            ("a10000000001", "a10000000002"),
            ("Vilket format vill du ha?", "Vilket format ska sparas?"),
            ("PDF", "HTML"),
            ("CSV", "JSON"),
            ("För utskrift.", "För läsning."),
            ("true", "false")
        ]
        for thread in [false, true] {
            let open = try summary(question, thread: thread)
            XCTAssertNotEqual(open, try summary("", thread: thread), "Closing the question must remove its buttons")
            for (before, after) in changes {
                let changed = question.replacingOccurrences(of: before, with: after)
                XCTAssertNotEqual(open, try summary(changed, thread: thread), "Lost \(before) in \(open.id)")
            }
        }
    }

    func testOlderQuestionsKeepTheirButtonsAndSendOnlyTheChosenLabel() throws {
        let json = #"""
        {"id":"anton-direct","jarvis":true,"asks":[
          {"id":"q","question":"Vilket format?","recommended":true,"at":0,
           "options":[{"label":"PDF","detail":"För utskrift"},{"label":"CSV","detail":""}]}
        ]}
        """#
        let team = try JarvisJSON.decoder.decode(TeamSummary.self, from: Data(json.utf8))
        let ask = try XCTUnwrap(team.asks.first)
        XCTAssertEqual(ask.at, 0)
        XCTAssertTrue(ask.recommended)
        let option = try XCTUnwrap(ask.options.first)
        let text = try XCTUnwrap(ask.answer(option))
        XCTAssertEqual(text, "> Vilket format?\n\nPDF")
        let api = API(pairing: Fixture.pairing)
        struct Body: Decodable { let team: String?; let to: String?; let text: String; let ask: String? }
        for chat in [ChatID.jarvis, .team("anton-direct-123456abcdef")] {
            let key = UUID()
            let request = api.say(text, to: chat, deliveryID: key, ask: ask.id)
            XCTAssertEqual(request.url?.path, "/api/say")
            XCTAssertEqual(request.httpMethod, "POST")
            XCTAssertEqual(request.value(forHTTPHeaderField: "Idempotency-Key"), key.uuidString)
            let body = try JSONDecoder().decode(Body.self, from: XCTUnwrap(request.httpBody))
            XCTAssertEqual(body.ask, "q")
            XCTAssertEqual(body.text, text)
            XCTAssertEqual(body.team, chat.teamID)
            XCTAssertEqual(body.to, chat == .jarvis ? nil : "lead")
            let plain = try JSONDecoder().decode(Body.self, from: XCTUnwrap(api.say(text, to: chat).httpBody))
            XCTAssertNil(plain.ask)
        }
    }

    func testOneUndecodableQuestionKeepsItsValidNeighboursAndDropsAllItsOptions() throws {
        let json = #"""
        {"id":"home","asks":[
          {"id":"first","question":"Format?","at":0,"recommended":true,
           "options":[{"label":"PDF","detail":"Print"},{"label":"CSV","detail":""}]},
          {"id":"broken","question":"Start work?","at":1,"recommended":true,
           "options":[{"label":"Start","detail":42},{"label":"Wait","detail":""},{"label":"Cancel","detail":""}]},
          {"id":"last","question":"When?","at":2,"recommended":false,
           "options":[{"label":"Now","detail":""},{"label":"Later","detail":"Tomorrow"}]}
        ]}
        """#
        let team = try JarvisJSON.decoder.decode(TeamSummary.self, from: Data(json.utf8))
        XCTAssertEqual(team.asks.map(\.id), ["first", "last"])
        let first = try XCTUnwrap(team.asks.first)
        let later = try XCTUnwrap(team.asks.last?.options.last)
        XCTAssertNil(first.answer(later))
        XCTAssertEqual(team.asks.last?.answer(later), "> When?\n\nLater")
    }

    func testOldHostsAndUnusableChoicesKeepTheRestOfTheChat() throws {
        let malformed = #"{"id":"q","question":"Which?","recommended":false,"at":42,"options":[{"label":"A","detail":""},{"label":"A","detail":"Again"}]}"#
        for suffix in ["", #","asks":null"#, #","asks":[{}]"#, #","asks":[\#(malformed)]"#] {
            let json = #"{"id":"home","name":"Anton"\#(suffix)}"#
            let team = try JarvisJSON.decoder.decode(TeamSummary.self, from: Data(json.utf8))
            XCTAssertEqual(team.name, "Anton")
            XCTAssertTrue(team.asks.isEmpty)
        }
    }
}
