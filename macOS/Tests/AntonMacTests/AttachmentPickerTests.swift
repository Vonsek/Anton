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

    @MainActor
    func testPickerSurvivesRoutineRefreshButIgnoresAChangedDraftEvenWithTheSameText() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        let file = try XCTUnwrap(URL(string: "file:incoming/notes.txt"))
        await model.pair(link)
        model.draft.text = "Review"
        let stale = try XCTUnwrap(model.attachmentDestination)
        model.draft.text = ""
        model.draft.text = "Review"
        model.finishAttachment(.success(file), for: stale)
        XCTAssertNil(model.draft.file)
        let current = try XCTUnwrap(model.attachmentDestination)
        await model.refresh()
        model.finishAttachment(.success(file), for: current)
        XCTAssertEqual(model.draft, Draft(text: "Review", file: file))
        let requests = await host.requests
        XCTAssertTrue(requests.allSatisfy { $0.url?.path == "/api/state" })
    }

    @MainActor
    func testPickerResultCannotCrossChatsOrSurviveASecondPairing() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        enum PickerError: Error { case unavailable }
        let file = try XCTUnwrap(URL(string: "file:incoming/report.pdf"))
        await model.pair(link)
        let home = try XCTUnwrap(model.attachmentDestination)
        await model.open(.team("p"))
        model.finishAttachment(.success(file), for: home)
        XCTAssertNil(model.draft.file)
        let project = try XCTUnwrap(model.attachmentDestination)
        model.finishAttachment(.success(file), for: project)
        XCTAssertEqual(model.draft.file, file)
        await model.open(.jarvis)
        model.finishAttachment(.success(file), for: home)
        XCTAssertNil(model.draft.file)

        let beforeDisconnect = try XCTUnwrap(model.attachmentDestination)
        model.disconnect()
        XCTAssertNil(model.attachmentDestination)
        await model.pair(link.replacingOccurrences(of: "pc.", with: "second."))
        model.finishAttachment(.success(file), for: beforeDisconnect)
        model.finishAttachment(.failure(PickerError.unavailable), for: beforeDisconnect)
        XCTAssertEqual(model.draft, Draft())
        XCTAssertNil(model.alert)
        let current = try XCTUnwrap(model.attachmentDestination)
        model.finishAttachment(.failure(PickerError.unavailable), for: current)
        XCTAssertNotNil(model.alert)
        let requests = await host.requests
        XCTAssertTrue(requests.allSatisfy { ["/api/state", "/api/team"].contains($0.url?.path ?? "") })
    }
}
