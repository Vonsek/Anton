import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

private func example(_ name: String) throws -> Data {
    let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()
    return try Data(contentsOf: root.appendingPathComponent("ios/JarvisKit/Tests/JarvisKitTests/Fixtures/contract-\(name).json"))
}

/// The host's recorded answers through the conversation model that the Mac and iPhone share.
private actor RecordedHost: HostTransport {
    private(set) var languages = Set<String?>()

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        languages.insert(request.value(forHTTPHeaderField: "X-Anton-Language"))
        switch request.url?.path {
        case "/api/state": return (200, try example("state"))
        case "/api/search": return (200, try example("search"))
        case "/api/history": return (200, try example("history"))
        case "/api/team":
            return (200, try example(request.url?.query?.contains("anton-direct") == true ? "thread" : "project"))
        case "/api/upload": return try reply("upload")
        case "/api/retry": return try reply("old error")
        default: return try reply("say")
        }
    }

    private func reply(_ name: String) throws -> (Int, Data) {
        let all = try JSONSerialization.jsonObject(with: example("replies")) as? [String: [String: Any]]
        let one = try XCTUnwrap(all?[name])
        return (try XCTUnwrap(one["status"] as? Int), try JSONSerialization.data(withJSONObject: XCTUnwrap(one["body"])))
    }
}

final class ContractTests: XCTestCase {
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)

    @MainActor
    func testTheSharedModelReadsTheRecordedHost() async throws {
        let host = RecordedHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertTrue(model.online)
        XCTAssertEqual(model.lines.count, 3)
        XCTAssertEqual(Words("en").live(.jarvis, in: model.state.current), "Anton is thinking… · 12 s")

        let tide = ChatID.team("anton-direct-1a2b3c4d5e6f")
        await model.open(tide)
        XCTAssertTrue(model.inThread)
        XCTAssertEqual(model.lines.count, 3)
        XCTAssertEqual(Words("en").live(tide, in: model.state.current), "Anton is running tests · 2 min")
        XCTAssertEqual(model.steps.map { Words("en").step($0) }, ["Reading march.csv", "Editing tides.ts", "Running tests"])

        await model.open(.jarvis)
        let named = try XCTUnwrap(model.lines.flatMap { MessageBlock.links(in: $0.shown) }.first)
        await model.follow(named.link, from: nil)
        XCTAssertEqual(model.chat, tide)
        XCTAssertEqual(model.trail.map(\.chat), [.jarvis])

        await model.searchConversations("tide")
        XCTAssertEqual(model.searchHits.map(\.chat), [.jarvis, tide])
        let opened = await model.openSearchHit(try XCTUnwrap(model.searchHits.last))
        XCTAssertTrue(opened)

        await model.open(.team("4d5e6f708192"))
        XCTAssertEqual(model.approval?.permission.tool, "terminalen")
        XCTAssertEqual(Words("en").tool(model.approval?.permission.tool ?? ""), "The terminal")
        let languages = await host.languages
        XCTAssertEqual(languages, [UserDefaults.standard.string(forKey: "language") ?? "en"])
    }

    @MainActor
    func testARefusalShowsTheHostsReason() async throws {
        let model = Workspace(vault: MemoryVault(), transport: RecordedHost())
        await model.pair(link)
        let need = try XCTUnwrap(model.state.urgentNeeds.first { $0.kind == .fix })
        await model.retryListed(try XCTUnwrap(model.listedInterruption(for: need)))
        XCTAssertEqual(model.alert, "This error is no longer current. Refresh to see the latest status.")
        XCTAssertTrue(model.paired)
    }

    func testUploadReplyKeepsItsIdentity() async throws {
        let id = try XCTUnwrap(UUID(uuidString: "0B8D9A52-6A3E-4C0F-9F5D-2F6F3F0A1C11"))
        let key = String(repeating: "a", count: 64)
        let pairing = Pairing(baseURL: try XCTUnwrap(URL(string: "https://pc.example.test")), key: key)
        let service = Service(api: API(pairing: pairing), transport: RecordedHost())
        let file = UploadSource(identity: .init(name: "chart.png", digest: Data()), bytes: Data([1]))
        let receipt = try await service.upload(file, to: .jarvis, id: id)
        XCTAssertTrue(receipt.keyed)
        XCTAssertEqual(MessageContent.preview("Bifogad fil: " + receipt.path), "chart.png")
    }

    func testFixedHostPhrasesFollowTheChosenLanguage() {
        XCTAssertEqual(Words("en").host("Tog för lång tid och avbröts."), "The request timed out.")
        XCTAssertEqual(Words("sv").host("webben"), "webben")
        XCTAssertEqual(Words("de").host("jarvis › create_task"), "jarvis › create_task")
    }
}
