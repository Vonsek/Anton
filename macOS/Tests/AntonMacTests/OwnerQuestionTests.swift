import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

private actor QuestionHost: HostTransport {
    private(set) var writes: [URLRequest] = []
    private var questions: [String]
    private var lost = false
    private var nextStateFailure: Int?
    private var beforeReply: (@MainActor @Sendable () async -> Void)?
    init(_ questions: [String]) { self.questions = questions }
    func present(_ next: [String]) { questions = next }
    func loseReply() { lost = true }
    func failNextState(status: Int) { nextStateFailure = status }
    func beforeNextReply(_ action: @escaping @MainActor @Sendable () async -> Void) { beforeReply = action }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        switch request.url?.path {
        case "/api/state":
            if let status = nextStateFailure {
                nextStateFailure = nil
                return (status, Data())
            }
            let asks = questions.joined(separator: ",")
            let snapshot = """
            {"jarvis_team":"home","jarvis":[],"teams":[
             {"id":"home","jarvis":true,"asks":[\(asks)]},
             {"id":"thread","thread":true,"asks":[\(asks)]},
             {"id":"project","thread":false,"asks":[\(asks)]}]}
            """
            return (200, Data(snapshot.utf8))
        case "/api/team":
            return (200, Data(#"{"id":"thread","launched":true,"messages":[]}"#.utf8))
        case "/api/say":
            writes.append(request)
            let action = beforeReply
            beforeReply = nil
            await action?()
            if lost { lost = false; throw URLError(.timedOut) }
            return (200, Data(#"{"ok":true}"#.utf8))
        default: return (404, Data())
        }
    }
}

final class OwnerQuestionTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)
    private let question = #"{"id":"q","question":"Which?","at":1200,"recommended":true,"options":[{"label":"PDF","detail":"Print"},{"label":"CSV","detail":""}]}"#

    @MainActor
    func testOneFailedPollKeepsTheQuestionButRejectsItsQueuedChoiceUntilRecovery() async throws {
        for chat in [ChatID.jarvis, .team("thread")] {
            for status in [503, 200] { // Temporary outage or a successful response with no body.
                let host = QuestionHost([question])
                let model = Workspace(vault: MemoryVault(), transport: host)
                await model.pair(link)
                await model.open(chat)
                model.draft.text = "Unsent"
                let shown = try XCTUnwrap(model.currentQuestions.first)
                let option = try XCTUnwrap(shown.ask.options.first)
                await host.failNextState(status: status)
                await model.refresh()
                XCTAssertTrue(model.online, "A single failed poll keeps the last snapshot")
                XCTAssertEqual(model.state.failures, 1)
                XCTAssertEqual(model.currentQuestions, [shown])
                await model.choose(option, for: shown)
                let stale = await host.writes
                XCTAssertTrue(stale.isEmpty, "A queued choice cannot start work from unconfirmed status")

                await host.present([])
                await model.refresh()
                XCTAssertTrue(model.currentQuestions.isEmpty)
                await model.choose(option, for: shown)
                let closed = await host.writes
                XCTAssertTrue(closed.isEmpty)

                let replacement = question.replacingOccurrences(of: #""q""#, with: #""next""#)
                await host.present([replacement])
                await model.refresh()
                let fresh = try XCTUnwrap(model.currentQuestions.first)
                XCTAssertEqual(fresh.ask.id, "next")
                await model.choose(option, for: shown)
                await model.choose(option, for: fresh)
                await model.choose(option, for: fresh)
                let sent = await host.writes
                XCTAssertEqual(sent.count, 1)
                struct Answer: Decodable { let ask: String; let team: String? }
                let reply = try JSONDecoder().decode(Answer.self, from: XCTUnwrap(sent.first?.httpBody))
                XCTAssertEqual(reply.ask, fresh.ask.id)
                XCTAssertEqual(reply.team, chat.teamID)
                XCTAssertEqual(model.draft.text, "Unsent")
            }
        }
    }

    @MainActor
    func testChoiceRetriesOncePerDeliveryWithoutTakingTheDraftOrAnotherQuestion() async throws {
        let next = question.replacingOccurrences(of: #""q""#, with: #""next""#)
        let host = QuestionHost([question, next])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertEqual(model.chatsNeedingAttention, [.jarvis, .team("thread")])
        let shown = try XCTUnwrap(model.currentQuestions.first)
        let option = try XCTUnwrap(shown.ask.options.first)
        let draft = Draft(text: "Separate draft", file: URL(fileURLWithPath: "/tmp/example.pdf"))
        model.draft = draft
        await host.loseReply()
        await model.choose(option, for: shown)
        XCTAssertNotNil(model.alert)
        await model.choose(option, for: shown)
        XCTAssertNil(model.alert)
        await model.choose(option, for: shown)
        await host.present([question.replacingOccurrences(of: "1200", with: "0"), next])
        await model.refresh()
        XCTAssertEqual(model.currentQuestions.map(\.ask.id), ["next"])
        XCTAssertEqual(model.draft, draft)
        let writes = await host.writes
        XCTAssertEqual(writes.count, 2)
        let keys = writes.compactMap { $0.value(forHTTPHeaderField: "Idempotency-Key") }
        XCTAssertEqual(keys.count, 2)
        XCTAssertEqual(Set(keys).count, 1)
        struct Answer: Decodable { let ask: String; let text: String; let files: [String]? }
        let body = try JSONDecoder().decode(Answer.self, from: XCTUnwrap(writes.last?.httpBody))
        XCTAssertEqual(body.ask, "q")
        XCTAssertEqual(body.text, "> Which?\n\nPDF")
        XCTAssertNil(body.files)
        await model.open(.team("thread"))
        XCTAssertEqual(model.currentQuestions.count, 2, "The same ID in a thread is independent")
        let thread = try XCTUnwrap(model.currentQuestions.first)
        await model.choose(option, for: thread)
        let sent = await host.writes
        XCTAssertEqual(sent.count, 3)
        XCTAssertNotEqual(sent.last?.value(forHTTPHeaderField: "Idempotency-Key"), keys.first)
        struct Destination: Decodable { let team: String }
        let destination = try JSONDecoder().decode(Destination.self, from: XCTUnwrap(sent.last?.httpBody))
        XCTAssertEqual(destination.team, "thread")
    }

    @MainActor
    func testReplyFromPreviousComputerCannotHideANewQuestionOrPublishItsError() async throws {
        let replacement = link.replacingOccurrences(of: "pc.", with: "second.")
        for lost in [false, true] {
            let host = QuestionHost([question])
            let model = Workspace(vault: MemoryVault(), transport: host)
            await model.pair(link)
            let shown = try XCTUnwrap(model.currentQuestions.first)
            let option = try XCTUnwrap(shown.ask.options.first)
            if lost { await host.loseReply() }
            await host.beforeNextReply {
                model.disconnect()
                await model.pair(replacement)
                model.draft.text = "For the second computer"
            }
            await model.choose(option, for: shown)
            XCTAssertEqual(model.host, "second.example.test")
            XCTAssertEqual(model.currentQuestions.map(\.ask.id), ["q"])
            XCTAssertEqual(model.draft.text, "For the second computer")
            XCTAssertNil(model.alert)
            XCTAssertFalse(model.working)
            let writes = await host.writes
            XCTAssertEqual(writes.map { $0.url?.host }, ["pc.example.test"])
        }
    }

    @MainActor
    func testClosedChangedOrRepairedQuestionsCannotReceiveOldTaps() async throws {
        let host = QuestionHost([question])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let shown = try XCTUnwrap(model.currentQuestions.first)
        let option = try XCTUnwrap(shown.ask.options.first)
        await model.open(.team("thread"))
        await model.choose(option, for: shown)
        await model.open(.jarvis)
        await host.present([question.replacingOccurrences(of: "Print", with: "Send")])
        await model.refresh()
        await model.choose(option, for: shown)
        let changed = try XCTUnwrap(model.currentQuestions.first)
        await model.choose(option, for: changed)
        await host.present([])
        await model.refresh()
        XCTAssertTrue(model.chatsNeedingAttention.isEmpty)
        await model.choose(option, for: shown)
        model.disconnect()
        await host.present([question])
        await model.pair(link)
        XCTAssertEqual(model.currentQuestions.count, 1)
        await model.choose(option, for: shown)
        let writes = await host.writes
        XCTAssertTrue(writes.isEmpty)
    }
}
