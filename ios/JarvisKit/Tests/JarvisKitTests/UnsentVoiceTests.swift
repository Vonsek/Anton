import XCTest
@testable import JarvisKit

final class UnsentVoiceTests: XCTestCase {
    private let first = URL(string: "https://pc.example.test")!, second = URL(string: "https://pc.example.test:8443")!

    private func root() -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        return folder
    }

    func testARecordingSurvivesARestartAndStaysWithItsComputerAndChat() throws {
        let root = root()
        let kept = VoiceShelf(root).keep(Data([1, 2]), in: .team("anton-direct-1a2b"), for: first)
        usleep(3_000)
        _ = VoiceShelf(root).keep(Data([3]), in: .jarvis, for: first)

        let shelf = VoiceShelf(root)
        XCTAssertTrue(shelf.waiting(for: second).isEmpty, "another computer never gets it")
        let waiting = shelf.waiting(for: first)
        XCTAssertEqual(waiting.map(\.id).first, kept.id)
        XCTAssertEqual(waiting.map(\.chat), [.team("anton-direct-1a2b"), .jarvis])
        XCTAssertEqual(waiting.map(\.computer), [first, first])
        XCTAssertEqual(try waiting.map { try $0.wav() }, [Data([1, 2]), Data([3])])

        shelf.remove(waiting[0])
        XCTAssertEqual(shelf.waiting(for: first).map(\.chat), [.jarvis])
        shelf.removeAll()
        XCTAssertTrue(shelf.waiting(for: first).isEmpty)
    }

    func testAnIDFromTheHostCannotLeaveTheFolder() throws {
        let root = root(), shelf = VoiceShelf(root)
        let voice = shelf.keep(Data([1]), in: .team("../../a_b/ö"), for: first)
        XCTAssertFalse(voice.id.contains("/"))
        XCTAssertEqual(shelf.waiting(for: first).map(\.chat), [.team("../../a_b/ö")])
        XCTAssertEqual(shelf.waiting(for: first).first?.id, voice.id)
    }

    func testARecordingThatCannotBeWrittenStaysInMemory() throws {
        let file = root()
        try Data().write(to: file)
        let voice = VoiceShelf(file).keep(Data([7]), in: .jarvis, for: first)
        XCTAssertEqual(try voice.wav(), Data([7]))
    }

    func testAChangedDraftGetsAnotherDeliveryIDAndARetryTheSame() throws {
        let draft = UUID()
        let sent = API.deliveryID(of: draft, text: "Look at this")
        XCTAssertEqual(API.deliveryID(of: draft, text: "Look at this"), sent)
        XCTAssertNotEqual(API.deliveryID(of: draft, text: "Look at this now"), sent)
        XCTAssertNotEqual(API.deliveryID(of: UUID(), text: "Look at this"), sent)
    }
}
