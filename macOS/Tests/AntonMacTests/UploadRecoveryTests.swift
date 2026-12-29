import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

private actor UploadHost: HostTransport {
    private(set) var requests = [URLRequest]()
    private var loseReplyAt: String?
    enum Mode: Sendable { case normal, legacy, mismatch, conflict }
    private var mode = Mode.normal
    func setMode(_ selected: Mode) { mode = selected }

    init(loseReplyAt: String?) { self.loseReplyAt = loseReplyAt }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        requests.append(request)
        let path = request.url?.path
        if let loseReplyAt, path == loseReplyAt {
            self.loseReplyAt = nil
            throw URLError(.networkConnectionLost)
        }
        let response: String
        switch path {
        case "/api/state":
            response = #"{"jarvis_team":"home","teams":[{"id":"home","jarvis":true},{"id":"p","name":"Atlas","launched":true}],"jarvis":[]}"#
        case "/api/team":
            response = #"{"id":"p","name":"Atlas","launched":true}"#
        case "/api/upload":
            if mode == .conflict { return (409, Data()) }
            var id = request.value(forHTTPHeaderField: "X-Anton-Upload-ID")
            if mode == .legacy { id = nil }
            if mode == .mismatch { id = UUID().uuidString }
            let receipt = id.map { #","upload_id":"\#($0)""# } ?? ""
            let target = request.url?.query?.contains("team=p") == true ? "p" : "home"
            response = #"{"ok":true,"path":"uploads/\#(target)/note.txt"\#(receipt)}"#
        case "/api/say":
            response = #"{"ok":true,"message_id":"accepted"}"#
        default:
            return (404, Data())
        }
        return (200, Data(response.utf8))
    }
}

final class UploadRecoveryTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)

    private func fixture() throws -> URL {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try Data("Synthetic file".utf8).write(to: file)
        addTeardownBlock { try FileManager.default.removeItem(at: file) }
        return file
    }

    @MainActor
    func testReselectingTheSameAttachmentAfterRestartReplaysEachInterruptedStep() async throws {
        let file = try fixture()
        for (chat, lost) in [(ChatID.jarvis, "/api/upload"), (.team("p"), "/api/say")] {
            let vault = MemoryVault()
            let host = UploadHost(loseReplyAt: lost)
            let first = Workspace(vault: vault, transport: host)
            await first.pair(link)
            await first.open(chat)
            first.draft.text = "Review this note"
            first.draft.file = file
            await first.send()
            XCTAssertNotNil(first.alert)
            XCTAssertEqual(first.draft.file, file)

            let reopened = Workspace(vault: vault, transport: host)
            await reopened.restore()
            await reopened.open(chat)
            XCTAssertEqual(reopened.draft, Draft(text: "Review this note"), "Text survives a restart, a file must be chosen again")
            let before = await host.requests.filter { $0.url?.path == "/api/upload" }
            XCTAssertEqual(before.count, 1)
            reopened.draft.text = "Review this note"
            reopened.draft.file = file
            await reopened.send()
            XCTAssertNil(reopened.alert)
            let requests = await host.requests
            let uploads = requests.filter { $0.url?.path == "/api/upload" }
            let ids = uploads.compactMap { $0.value(forHTTPHeaderField: "X-Anton-Upload-ID") }
            XCTAssertEqual(uploads.count, 2)
            XCTAssertEqual(ids.count, 2, "Both uploads must carry the upload ID header")
            XCTAssertEqual(Set(ids).count, 1, "The same selected file must reuse its original upload ID")
            let writes = requests.filter { $0.url?.path == "/api/say" }
            let keys = try writes.map { try XCTUnwrap($0.value(forHTTPHeaderField: "Idempotency-Key")) }
            XCTAssertEqual(keys.count, lost == "/api/say" ? 2 : 1)
            XCTAssertEqual(Set(keys).count, 1, "Losing the send acknowledgement must not start another turn")
            XCTAssertNil(vault.recoveryData)
        }
    }

    @MainActor
    func testAChangedFileAtTheSameURLRequiresANewUploadAndMessage() async throws {
        let file = try fixture()
        let vault = MemoryVault()
        let host = UploadHost(loseReplyAt: "/api/say")
        let model = Workspace(vault: vault, transport: host)
        await model.pair(link)
        model.draft.file = file
        model.draft.text = "Review this note"
        await model.send()
        let pending = String(decoding: try XCTUnwrap(vault.recoveryData), as: UTF8.self)
        for sensitive in [file.path, file.lastPathComponent, "uploads/", "note.txt", "Synthetic file", model.draft.text] {
            XCTAssertFalse(pending.contains(sensitive))
        }
        let replacement = Data("Synthetic edit".utf8)
        try replacement.write(to: file)
        await model.send()
        XCTAssertNil(model.alert)
        let requests = await host.requests
        let uploads = requests.filter { $0.url?.path == "/api/upload" }
        let ids = try uploads.map { try XCTUnwrap($0.value(forHTTPHeaderField: "X-Anton-Upload-ID")) }
        XCTAssertEqual(Set(ids).count, 2)
        XCTAssertEqual(uploads.last?.httpBody, replacement)
        let sends = requests.filter { $0.url?.path == "/api/say" }
        let keys = try sends.map { try XCTUnwrap($0.value(forHTTPHeaderField: "Idempotency-Key")) }
        XCTAssertEqual(Set(keys).count, 2)
        XCTAssertTrue(Set(ids).isDisjoint(with: keys))
        XCTAssertNil(vault.recoveryData)
    }

    @MainActor
    func testLegacyHostCanReuseTheUploadWhileTheWindowIsOpen() async throws {
        let host = UploadHost(loseReplyAt: "/api/say")
        await host.setMode(.legacy)
        let vault = MemoryVault()
        let model = Workspace(vault: vault, transport: host)
        await model.pair(link)
        model.draft.file = try fixture()
        await model.send()
        XCTAssertNotNil(model.alert)
        XCTAssertNil(vault.recoveryData, "A host without receipts cannot confirm a durable upload identity")
        await model.send()
        XCTAssertNil(model.alert)
        let requests = await host.requests
        XCTAssertEqual(requests.filter { $0.url?.path == "/api/upload" }.count, 1)
        let sends = requests.filter { $0.url?.path == "/api/say" }
        let keys = try sends.map { try XCTUnwrap($0.value(forHTTPHeaderField: "Idempotency-Key")) }
        XCTAssertEqual(keys.count, 2)
        XCTAssertEqual(Set(keys).count, 1)
    }

    @MainActor
    func testAConflictOrMismatchedReceiptCannotSendTheWrongAttachment() async throws {
        let file = try fixture()
        for mode in [UploadHost.Mode.mismatch, .conflict] {
            let host = UploadHost(loseReplyAt: nil)
            await host.setMode(mode)
            let model = Workspace(vault: MemoryVault(), transport: host)
            await model.pair(link)
            model.draft.file = file
            await model.send()
            XCTAssertNotNil(model.alert)
            XCTAssertEqual(model.draft.file, file)
            let requests = await host.requests
            XCTAssertFalse(requests.contains { $0.url?.path == "/api/say" })
            XCTAssertEqual(requests.filter { $0.url?.path == "/api/upload" }.count, 1)
        }
    }

    @MainActor
    func testOlderHostAfterRestartCannotSilentlyReplaceAKeyedUpload() async throws {
        let file = try fixture()
        let host = UploadHost(loseReplyAt: "/api/say")
        let vault = MemoryVault()
        let first = Workspace(vault: vault, transport: host)
        await first.pair(link)
        first.draft.file = file
        await first.send()
        await host.setMode(.legacy)
        let reopened = Workspace(vault: vault, transport: host)
        await reopened.restore()
        reopened.draft.file = file
        await reopened.send()
        XCTAssertNotNil(reopened.alert)
        XCTAssertEqual(reopened.draft.file, file)
        let sends = await host.requests.filter { $0.url?.path == "/api/say" }
        XCTAssertEqual(sends.count, 1)
    }
}
