import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

final class AttachmentPickerTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)

    @MainActor
    func testLateFilePickerWriteWhileUnpairedCannotPopulateTheNextPCsDraft() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        let file = try XCTUnwrap(URL(string: "file:incoming/notes.txt"))
        await model.pair(link)
        XCTAssertTrue(model.paired)
        model.draft.text = "First PC"
        model.disconnect()
        // The picker can finish after a poll has revoked this connection.
        // Match the composer's binding write. This URL is never opened.
        model.draft.file = file
        XCTAssertNil(model.draft.file)
        await model.pair(link.replacingOccurrences(of: "pc.", with: "second."))
        XCTAssertEqual(model.host, "second.example.test")
        XCTAssertEqual(model.draft, Draft())
        XCTAssertFalse(model.canSend)
        model.draft.file = file
        XCTAssertEqual(model.draft.file, file, "The new PC still accepts a deliberate selection")
        let requests = await host.requests
        XCTAssertTrue(requests.allSatisfy { $0.url?.path == "/api/state" })
    }
}
