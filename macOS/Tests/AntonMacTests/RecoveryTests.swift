import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

final class RecoveryTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)

    @MainActor
    func testManualRetryAfterRestartReusesOnlyTheUnconfirmedDeliveryID() async throws {
        for chat in [ChatID.jarvis, .team("p")] {
            let vault = MemoryVault()
            let host = FixtureHost()
            let text = "Check the latest draft"
            do {
                let first = Workspace(vault: vault, transport: host)
                await first.pair(link)
                await first.open(chat)
                first.draft.text = text
                await host.loseNextAnswer()
                await first.send()
                XCTAssertNotNil(first.alert)
            }

            let reopened = Workspace(vault: vault, transport: host)
            await reopened.restore()
            await reopened.open(chat)
            XCTAssertTrue(reopened.online)
            XCTAssertFalse(reopened.draft.hasContent)
            let before = await host.requests.filter { $0.url?.path == "/api/say" }
            XCTAssertEqual(before.count, 1, "Restoring a session must never send a message")
            reopened.draft.text = text
            await reopened.send()
            XCTAssertNil(reopened.alert)

            let confirmed = Workspace(vault: vault, transport: host)
            await confirmed.restore()
            await confirmed.open(chat)
            confirmed.draft.text = text
            await confirmed.send()
            let writes = await host.requests.filter { $0.url?.path == "/api/say" }
            let keys = try writes.map { try XCTUnwrap($0.value(forHTTPHeaderField: "Idempotency-Key")) }
            XCTAssertEqual(keys.count, 3)
            guard keys.count == 3 else { continue }
            XCTAssertEqual(keys[0], keys[1], "A lost reply must not start a second turn after restarting")
            XCTAssertNotEqual(keys[1], keys[2], "An acknowledged delivery must not absorb a later identical message")
        }
    }
}
