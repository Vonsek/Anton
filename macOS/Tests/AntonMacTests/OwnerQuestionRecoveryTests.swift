import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

private actor QuestionRecoveryHost: HostTransport {
    enum Endpoint: String, Sendable {
        case state = "/api/state"
        case team = "/api/team"
    }

    private var unavailable: Endpoint?
    private(set) var writes: [URLRequest] = []
    private(set) var pollPaths: [String] = []

    func failOnce(_ endpoint: Endpoint) {
        pollPaths = []
        unavailable = endpoint
    }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        if let unavailable, let path = request.url?.path {
            pollPaths.append(path)
            if path == unavailable.rawValue {
                self.unavailable = nil
                return (503, Data())
            }
        }
        switch request.url?.path {
        case "/api/state":
            // Repeat exactly the same question even on the first poll after a successful answer.
            let ask = #"{"id":"format","question":"Which format?","at":1200,"recommended":false,"options":[{"label":"PDF","detail":"Print"},{"label":"CSV","detail":"Table"}]}"#
            let state = """
            {"jarvis_team":"home","jarvis":[],"teams":[
              {"id":"home","jarvis":true,"asks":[\(ask)]},
              {"id":"thread","thread":true,"asks":[\(ask)]}]}
            """
            return (200, Data(state.utf8))
        case "/api/team" where request.url?.query == "id=thread":
            return (200, Data(#"{"id":"thread","launched":true,"messages":[]}"#.utf8))
        case "/api/say":
            writes.append(request)
            return (200, Data(#"{"ok":true}"#.utf8))
        default: return (404, Data())
        }
    }
}

final class OwnerQuestionRecoveryTests: XCTestCase {
    @MainActor
    func testUnchangedQuestionAllowsOneAnswerAfterStateRecoversFrom503() async throws {
        for chat in [ChatID.jarvis, .team("thread")] {
            try await checkRecovery(in: chat, failing: .state)
        }
    }

    @MainActor
    func testFreshStateCannotEnableAChoiceUntilThreadDetailAlsoRecovers() async throws {
        try await checkRecovery(in: .team("thread"), failing: .team)
    }

    @MainActor
    private func checkRecovery(in chat: ChatID, failing endpoint: QuestionRecoveryHost.Endpoint) async throws {
        let host = QuestionRecoveryHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair("https://pc.example.test/?k=" + String(repeating: "a", count: 64))
        await model.open(chat)
        let shown = try XCTUnwrap(model.currentQuestions.first)
        let option = try XCTUnwrap(shown.ask.options.last)
        XCTAssertTrue(model.canChoose)

        await host.failOnce(endpoint)
        await model.refresh()
        let paths = await host.pollPaths
        XCTAssertEqual(paths, endpoint == .team ? ["/api/state", "/api/team"] : ["/api/state"])
        XCTAssertTrue(model.online)
        XCTAssertEqual(model.state.failures, 1)
        XCTAssertEqual(model.currentQuestions, [shown])
        XCTAssertFalse(model.canChoose)
        await model.choose(option, for: shown)
        let stale = await host.writes
        XCTAssertTrue(stale.isEmpty)

        await model.refresh()
        XCTAssertEqual(model.state.failures, 0)
        XCTAssertTrue(model.canChoose)
        let recovered = try XCTUnwrap(model.currentQuestions.first)
        XCTAssertEqual(recovered, shown)
        let automatic = await host.writes
        XCTAssertTrue(automatic.isEmpty, "Recovery alone must not send the blocked answer")
        await model.choose(option, for: recovered)
        XCTAssertTrue(model.currentQuestions.isEmpty)
        await model.choose(option, for: recovered)
        let sent = await host.writes
        XCTAssertEqual(sent.count, 1)
        XCTAssertEqual(sent.first?.httpMethod, "POST")
        struct Answer: Decodable { let team: String?; let ask: String; let text: String }
        let answer = try JSONDecoder().decode(Answer.self, from: XCTUnwrap(sent.first?.httpBody))
        XCTAssertEqual(answer.team, chat.teamID)
        XCTAssertEqual(answer.ask, "format")
        XCTAssertEqual(answer.text, "> Which format?\n\nCSV")
    }
}
