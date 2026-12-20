import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

final class ComposerTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)

    @MainActor
    func testReplyFromWindowsClearsOnlyTheSubmittedDraftRevisionInItsChat() async throws {
        for target in [ChatID.jarvis, .team("p")] {
            let other: ChatID = target == .jarvis ? .team("p") : .jarvis
            for retyped in [false, true] {
                let host = FixtureHost()
                let model = Workspace(vault: MemoryVault(), transport: host)
                await model.pair(link)
                await model.open(target)
                model.draft.text = "Check again"
                await host.holdNextResponse()
                let submitted = Task { await model.send() }
                for _ in 0..<200 {
                    if await host.waiting { break }
                    try await Task.sleep(for: .milliseconds(5))
                }
                let waiting = await host.waiting
                XCTAssertTrue(model.canType)
                if retyped {
                    model.draft.text = ""
                    model.draft.text = "Check again"
                }
                XCTAssertFalse(model.canSend)
                await model.send()
                await model.open(other)
                XCTAssertTrue(model.canType)
                model.draft.text = "A note for the other chat"
                await host.releaseResponse()
                await submitted.value
                XCTAssertTrue(waiting)
                XCTAssertEqual(model.draft.text, "A note for the other chat")
                await model.open(target)
                XCTAssertEqual(model.draft.text, retyped ? "Check again" : "",
                               "Only an unchanged draft in the submitted chat may be cleared")
                let writes = await host.requests.filter { $0.url?.path == "/api/say" }
                XCTAssertEqual(writes.count, 1, "Editing a new draft must not send another request")
            }
        }
    }

    @MainActor
    func testFailedDeliveryLeavesNewTypingAndNeverSendsItAutomatically() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        model.draft.text = "First request"
        await host.loseNextAnswer()
        await host.holdNextResponse()
        let first = Task { await model.send() }
        for _ in 0..<200 {
            if await host.waiting { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let waiting = await host.waiting
        XCTAssertTrue(model.canType)
        model.draft.text = "Next request"
        await host.releaseResponse()
        await first.value
        XCTAssertTrue(waiting)
        XCTAssertNotNil(model.alert)
        XCTAssertEqual(model.draft.text, "Next request")
        let before = await host.requests.filter { $0.url?.path == "/api/say" }
        XCTAssertEqual(before.count, 1)
        await model.send()
        let sends = await host.requests.filter { $0.url?.path == "/api/say" }
        let ids = try sends.map { try XCTUnwrap($0.value(forHTTPHeaderField: "Idempotency-Key")) }
        XCTAssertEqual(Set(ids).count, 2)
        XCTAssertFalse(model.draft.hasContent)
    }

    @MainActor
    func testSavingAnEditKeepsTheOriginalDraftAndLocksTheHistoricalText() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        model.draft.text = "Still composing"
        model.edit(try XCTUnwrap(model.lines.first))
        model.draft.text = "Revised text"
        XCTAssertTrue(model.canType)
        await host.holdNextResponse()
        let saving = Task { await model.send() }
        for _ in 0..<200 {
            if await host.waiting { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let waiting = await host.waiting
        XCTAssertFalse(model.canType)
        await host.releaseResponse()
        await saving.value
        XCTAssertTrue(waiting)
        XCTAssertTrue(model.canType)
        XCTAssertEqual(model.draft.text, "Still composing")
        XCTAssertNil(model.draft.editing)
    }
}
