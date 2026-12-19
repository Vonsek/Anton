import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

private actor UploadHost: HostTransport {
    private(set) var requests = [URLRequest]()
    private var loseReplyAt: String?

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
            let id = request.value(forHTTPHeaderField: "X-Anton-Upload-ID")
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
            XCTAssertFalse(reopened.draft.hasContent)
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
}
