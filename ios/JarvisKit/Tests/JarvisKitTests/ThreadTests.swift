import XCTest
@testable import JarvisKit

final class ThreadTests: XCTestCase {
    private func state(_ json: String) throws -> JarvisState {
        try Response.decode(JarvisState.self, status: 200, body: Data(json.utf8))
    }

    private let host = """
    {"jarvis_team":"home","teams":[
      {"id":"home","jarvis":true,"thread":false,"project":null},
      {"id":"p","name":"Atlas","launched":true,"thread":false},
      {"id":"home-a","name":"Ny tråd","thread":true,"project":null,"last":null},
      {"id":"home-b","name":"Fix the map","launched":true,"status":"working","lead_busy":true,"activity":"Reads a file",
       "unread":2,"thread":true,"project":"atlas","last":{"from":"user","text":"Go","at":10}},
      {"id":"home-c","name":"Trip","thread":true,"last":{"from":"Anton","text":"Done","at":20}}]}
    """

    func testThreadsAreSeparateFromProjectsWithNewestFirst() throws {
        let snapshot = try state(host)
        XCTAssertTrue(snapshot.supportsThreads)
        let threads = Present.threads(snapshot)
        XCTAssertEqual(threads.map(\.id), [.team("home-a"), .team("home-c"), .team("home-b")])
        XCTAssertEqual(threads.last?.project, "atlas")
        XCTAssertEqual(threads.last?.unread, 2)
        XCTAssertEqual(threads.last?.busy, true)
        XCTAssertEqual(threads.last?.activity, "Reads a file")
        XCTAssertEqual(Present.chatRows(snapshot).filter { !$0.isThread && !$0.isJarvis }.map(\.name), ["Atlas"])
        XCTAssertTrue(try XCTUnwrap(snapshot.team("home-a")).isUntitledThread)
        XCTAssertFalse(try XCTUnwrap(snapshot.team("home-c")).isUntitledThread)
    }

    func testAStoppedThreadStillAcceptsMessages() throws {
        let snapshot = try state(host)
        XCTAssertFalse(Present.isStopped(.team("home-a"), state: snapshot))
    }

    func testOlderHostsKeepTheirProjectsAndOfferNoThreads() throws {
        let snapshot = try Fixture.state()
        XCTAssertFalse(snapshot.supportsThreads)
        XCTAssertTrue(snapshot.projects.isEmpty)
        XCTAssertTrue(Present.threads(snapshot).isEmpty)
        XCTAssertEqual(Present.chatRows(snapshot).count, 3)
    }

    func testThreadShowsOwnerMessagesToAntonAndBriefsFromTheMainChat() throws {
        let json = """
        {"id":"home-b","members":[{"id":"m","name":"Anton","lead":false}],"messages":[
          {"id":"1","from":"@anton","to":"Anton","text":"Brief","at":1},
          {"id":"2","from":"user","to":"Anton","text":"Go","at":2},
          {"id":"3","from":"Anton","to":"user","text":"Done","at":3},
          {"id":"4","from":"system","to":"Anton","text":"Hidden","at":4}]}
        """
        let detail = try Response.decode(TeamDetail.self, status: 200, body: Data(json.utf8))
        let chat = ChatID.team("home-b")
        XCTAssertEqual(Present.lines(for: chat, state: try state(host), detail: detail).map(\.messageID), ["1", "2", "3"])
        XCTAssertEqual(Present.lines(for: chat, state: nil, detail: detail).map(\.messageID), ["3"],
                       "a project still hides traffic between its agents")
    }

    func testThreadHistoryAcceptsBriefsButAProjectPageDoesNot() throws {
        let json = #"{"team":"home-b","messages":[{"id":"1","from":"@anton","to":"Anton","text":"Brief","at":1},{"id":"2","from":"user","to":"Anton","text":"Go","at":2}]}"#
        let page = try Response.decode(HistoryPage.self, status: 200, body: Data(json.utf8))
        let rows = try page.rows(for: .team("home-b"), hostTeam: "home-b", until: "2", lead: "lead", direct: true)
        XCTAssertEqual(rows.map(\.id), ["1", "2"])
        XCTAssertThrowsError(try page.rows(for: .team("home-b"), hostTeam: "home-b", until: "2", lead: "lead"))
    }

    func testThreadRequests() throws {
        func body(_ request: URLRequest) throws -> [String: String] {
            try JSONDecoder().decode([String: String].self, from: XCTUnwrap(request.httpBody))
        }
        let api = API(pairing: Fixture.pairing)
        XCTAssertEqual(api.newThread().url?.path, "/api/new-thread")
        XCTAssertEqual(try body(api.newThread()), [:])
        XCTAssertEqual(try body(api.newThread(project: "sample/project")), ["project": "sample/project"])
        let id = UUID()
        XCTAssertEqual(api.newThread(requestID: id).value(forHTTPHeaderField: "Idempotency-Key"), id.uuidString)
        XCTAssertEqual(api.archiveThread("home-b").url?.path, "/api/archive-thread")
        XCTAssertEqual(try body(api.archiveThread("home-b")), ["team": "home-b"])
    }
}
