import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

/// Keeps what it was sent, and recognizes a delivery it already has, as Windows does.
private actor RememberingHost: HostTransport {
    private var rows = [(id: String, from: String, text: String)]()
    private var deliveries = [String: String]()
    private var dropNext = false
    var sent: Int { rows.filter { $0.from == "user" }.count }
    func loseNextAnswer() { dropNext = true }
    func reply(_ text: String) { rows.append((id: "row-\(rows.count)", from: "lead", text: text)) }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        guard request.url?.path == "/api/say" else {
            let lines = rows.enumerated().map { index, row in
                #"{"id":"\#(row.id)","from":"\#(row.from)","to":"\#(row.from == "user" ? "lead" : "user")","text":"\#(row.text)","at":\#(index + 1)}"#
            }
            let state = #"{"jarvis_team":"home","teams":[{"id":"home","jarvis":true}],"jarvis":[\#(lines.joined(separator: ","))]}"#
            return (200, Data(state.utf8))
        }
        struct Say: Decodable { let text: String }
        let text = try JSONDecoder().decode(Say.self, from: request.httpBody ?? Data()).text
        let key = request.value(forHTTPHeaderField: "Idempotency-Key") ?? ""
        if deliveries[key] == nil {
            deliveries[key] = "row-\(rows.count)"
            rows.append((id: "row-\(rows.count)", from: "user", text: text))
        }
        if dropNext {
            dropNext = false
            throw URLError(.networkConnectionLost)
        }
        return (200, Data(#"{"ok":true,"message_id":"\#(deliveries[key] ?? "")"}"#.utf8))
    }
}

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
            XCTAssertEqual(reopened.draft, Draft(text: text), "Unsent text must survive a restart")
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

    @MainActor
    func testTheSameWordsWrittenAgainAreANewMessage() async throws {
        for restarted in [false, true] {
            let vault = MemoryVault(), host = RememberingHost()
            var model = Workspace(vault: vault, transport: host)
            await model.pair(link)
            model.draft.text = "Yes"
            await host.loseNextAnswer()
            await model.send()
            XCTAssertNotNil(model.alert)
            if restarted {
                model = Workspace(vault: vault, transport: host)
                await model.restore()
            }
            XCTAssertEqual(model.draft.text, "Yes")
            // The owner sees that the first one arrived, clears it and answers a later question.
            model.draft.text = ""
            model.draft.text = "Yes"
            await model.send()
            let sent = await host.sent
            XCTAssertEqual(sent, 2, "restarted: \(restarted)")
            XCTAssertNil(model.alert)
            XCTAssertNil(vault.recoveryData)
        }
    }

    /// Whatever Anton has written since, pressing Send on the same draft must not repeat an order.
    @MainActor
    func testAnUntouchedDraftIsNeverDeliveredTwice() async throws {
        for restarted in [false, true] {
            let vault = MemoryVault(), host = RememberingHost()
            var model = Workspace(vault: vault, transport: host)
            await model.pair(link)
            model.draft.text = "Publish it"
            await host.loseNextAnswer()
            await model.send()
            await host.reply("The tests are green.")
            if restarted {
                model = Workspace(vault: vault, transport: host)
                await model.restore()
            }
            await model.refresh()
            XCTAssertEqual(model.lines.filter(\.isMine).count, 1)
            await model.send()
            let sent = await host.sent
            XCTAssertEqual(sent, 1, "restarted: \(restarted)")
            XCTAssertEqual(model.lines.filter(\.isMine).count, 1)
            XCTAssertFalse(model.draft.hasContent)
            XCTAssertNil(model.alert)
            XCTAssertNil(vault.recoveryData)
        }
    }

    @MainActor
    func testADraftWhoseFileWasRemovedAndChosenAgainIsANewMessage() async throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try Data("Synthetic file".utf8).write(to: file)
        addTeardownBlock { try FileManager.default.removeItem(at: file) }
        let host = FixtureHost(), model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        model.draft.text = "Look at this"
        model.draft.file = file
        // The upload is answered and the message is not.
        await host.loseNextAnswer()
        await model.send()
        XCTAssertNotNil(model.alert)
        model.draft.file = nil
        model.draft.file = file
        await model.send()
        XCTAssertNil(model.alert)
        let writes = await host.requests.filter { $0.url?.path == "/api/say" }
        XCTAssertEqual(Set(writes.compactMap { $0.value(forHTTPHeaderField: "Idempotency-Key") }).count, 2)
    }

    @MainActor
    func testANewKeyForTheSameComputerKeepsTheRetryThroughARestart() async throws {
        for restarted in [false, true] { try await retryWithANewKey(afterARestart: restarted) }
    }

    @MainActor
    private func retryWithANewKey(afterARestart restarted: Bool) async throws {
        let vault = MemoryVault(), host = FixtureHost()
        var first = Workspace(vault: vault, transport: host)
        await first.pair(link)
        first.draft.text = "Check the latest draft"
        await host.loseNextAnswer()
        await first.send()
        if restarted {
            first = Workspace(vault: vault, transport: host)
            await first.restore()
        }
        await host.respond(with: 401)
        await first.refresh()
        await host.respond(with: 200)
        await first.pair("https://pc.example.test/?k=" + String(repeating: "b", count: 64))
        XCTAssertTrue(first.online)

        let reopened = Workspace(vault: vault, transport: host)
        await reopened.restore()
        XCTAssertEqual(reopened.draft.text, "Check the latest draft")
        await reopened.send()
        let writes = await host.requests.filter { $0.url?.path == "/api/say" }
        let keys = try writes.map { try XCTUnwrap($0.value(forHTTPHeaderField: "Idempotency-Key")) }
        XCTAssertEqual(keys.count, 2)
        XCTAssertEqual(Set(keys).count, 1, "the message can already be there, restarted: \(restarted)")
    }

    @MainActor
    func testRestartKeepsSeparateRetriesForIdenticalTextUntilEachIsAcknowledged() async throws {
        let vault = MemoryVault()
        let host = FixtureHost()
        let first = Workspace(vault: vault, transport: host)
        await first.pair(link)
        let text = "Identical in both chats"
        for chat in [ChatID.jarvis, .team("p")] {
            await first.open(chat)
            first.draft.text = text
            await host.loseNextAnswer()
            await first.send()
        }
        struct Marker: Decodable { let id: UUID; let scope: Data; let fingerprint: Data }
        let bytes = try XCTUnwrap(vault.recoveryData)
        let stored = String(decoding: bytes, as: UTF8.self)
        XCTAssertFalse(stored.contains(text))
        XCTAssertFalse(stored.contains("pc.example.test"))
        XCTAssertFalse(stored.contains(String(repeating: "a", count: 64)))
        let markers = try JSONDecoder().decode([Marker].self, from: bytes)
        XCTAssertEqual(Set(markers.map(\.scope)).count, 2)
        XCTAssertEqual(Set(markers.map(\.fingerprint)).count, 2)
        XCTAssertTrue(markers.allSatisfy { $0.scope.count == 32 && $0.fingerprint.count == 32 })

        for chat in [ChatID.team("p"), .jarvis] {
            let reopened = Workspace(vault: vault, transport: host)
            await reopened.restore()
            await reopened.open(chat)
            reopened.draft.text = text
            await reopened.send()
            XCTAssertNil(reopened.alert)
            XCTAssertTrue(reopened.state.pending[chat, default: []].isEmpty)
        }
        let writes = await host.requests.filter { $0.url?.path == "/api/say" }
        let keys = try writes.map { try XCTUnwrap($0.value(forHTTPHeaderField: "Idempotency-Key")) }
        let saved = markers.map { $0.id.uuidString }
        XCTAssertEqual(keys, saved + Array(saved.reversed()))
        XCTAssertNil(vault.recoveryData)
    }

    func testRestartExcludesOtherHostsChangedTextRotatedKeysAndUploads() throws {
        let first = try Pairing.desktopLink(address: link).get()
        var other = first
        other.baseURL = try XCTUnwrap(URL(string: "https://another.example.test"))
        var rotated = first
        rotated.key = String(repeating: "b", count: 64)
        let note = "> Initial question\n\nFollow up"
        let initial = try DeliveryRecovery(saved: nil, pairing: first, chat: .jarvis, text: note, inMemoryID: nil)
        let retry = try DeliveryRecovery(saved: initial.pending, pairing: first, chat: .jarvis, text: note, inMemoryID: nil)
        XCTAssertEqual(retry.id, initial.id)
        XCTAssertTrue(retry.retry)
        let variations: [(Pairing, String?)] = [(other, note), (rotated, note), (first, "Changed"), (first, nil)]
        for (pairing, text) in variations {
            let fresh = try DeliveryRecovery(saved: initial.pending, pairing: pairing, chat: .jarvis,
                                             text: text, inMemoryID: nil)
            XCTAssertNotEqual(fresh.id, initial.id)
            XCTAssertFalse(fresh.retry)
        }
        let upload = try DeliveryRecovery(saved: nil, pairing: first, chat: .jarvis, text: nil, inMemoryID: nil)
        XCTAssertNil(upload.pending)
        let fileRetry = try DeliveryRecovery(saved: nil, pairing: first, chat: .jarvis, text: nil, inMemoryID: upload.id)
        XCTAssertEqual(fileRetry.id, upload.id)
        XCTAssertTrue(fileRetry.retry)
    }

    @MainActor
    func testUnconfirmedDeliveryIsRecordedBeforeSendingAndRemovedOnDisconnect() async throws {
        let vault = MemoryVault()
        let host = FixtureHost()
        let model = Workspace(vault: vault, transport: host)
        await model.pair(link)
        model.draft.text = "Held request"
        await host.holdNextResponse()
        let request = Task { await model.send() }
        for _ in 0..<200 {
            if await host.waiting { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let waiting = await host.waiting
        let before = vault.recoveryData
        model.disconnect()
        XCTAssertNil(vault.recoveryData)
        await host.releaseResponse()
        await request.value
        XCTAssertTrue(waiting)
        XCTAssertNotNil(before)
        XCTAssertNil(vault.recoveryData)
        await model.pair(link)
        model.draft.text = "Held request"
        await model.send()
        let writes = await host.requests.filter { $0.url?.path == "/api/say" }
        let keys = try writes.map { try XCTUnwrap($0.value(forHTTPHeaderField: "Idempotency-Key")) }
        XCTAssertEqual(Set(keys).count, 2)
    }

    @MainActor
    func testInvalidLocalMetadataRequiresASecondExplicitSend() async {
        let vault = MemoryVault()
        let host = FixtureHost()
        let model = Workspace(vault: vault, transport: host)
        await model.pair(link)
        vault.recoveryData = Data("invalid".utf8)
        model.draft.text = "Review this request"
        await model.send()
        let writes = await host.requests.filter { $0.url?.path == "/api/say" }
        XCTAssertTrue(writes.isEmpty)
        XCTAssertNotNil(model.alert)
        XCTAssertEqual(model.draft.text, "Review this request")
        XCTAssertNil(vault.recoveryData)
        await model.send()
        let retry = await host.requests.filter { $0.url?.path == "/api/say" }
        XCTAssertEqual(retry.count, 1)
        XCTAssertNil(model.alert)
    }
}
