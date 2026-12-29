import XCTest
@testable import JarvisKit

final class ChatMemoryMapTests: XCTestCase {
    private let owner = """
    {"id":"one","from":"user","to":"Anton","at":1,"text":"File details","saved":[
      {"id":"tea","text":"Tea <b>only</b>","replaced":"Old preference","removed":false,"map_source":true},
      {"id":"gone","text":"Forgotten","removed":true,"map_source":true},
      {"id":"legacy","text":"Legacy","removed":false},
      {"id":"file","text":"File details","removed":false,"map_source":false},
      {"id":"bad","text":"Missing removal","map_source":true}, {},
      {"id":"bad","text":"String flag","removed":false,"map_source":"true"},
      {"id":"milk","text":"Milk","removed":false,"map_source":true}]}
    """

    private func live(_ messages: String, chat: ChatID = .jarvis) throws -> AppState {
        let json = """
        {"jarvis_team":"home","teams":[{"id":"home","jarvis":true},
         {"id":"t","thread":true},{"id":"p","thread":false}],"jarvis":[\(messages)]}
        """
        var state = AppState()
        state.snapshot = try JarvisJSON.decoder.decode(JarvisState.self, from: Data(json.utf8))
        state.connection = .online
        state.openChat = chat
        if let id = chat.teamID {
            let detail = #"{"id":"\#(id)","members":[{"name":"Anton","lead":true}],"messages":[\#(messages)]}"#
            state.detail = try JarvisJSON.decoder.decode(TeamDetail.self, from: Data(detail.utf8))
        }
        return state
    }

    func testOnlyVerifiedActiveNotesAreSearchableAndMalformedNeighborsStayIsolated() throws {
        let state = try live(owner)
        let notes = try XCTUnwrap(state.snapshot?.jarvis.first?.saved)
        XCTAssertEqual(notes.map(\.id), ["tea", "gone", "legacy", "file", "milk"])
        XCTAssertEqual(notes.first?.replaced, "Old preference")
        let graph = try XCTUnwrap(ChatMemoryMap(state: state))
        XCTAssertEqual(graph.page().selected?.notes.map(\.id), ["tea", "milk"])
        XCTAssertEqual(graph.page(query: " tEA ").selected?.notes.map(\.text), ["Tea <b>only</b>"])
        for word in ["Old preference", "Forgotten", "Legacy", "File details", "Missing removal", "String flag"] {
            XCTAssertTrue(graph.page(query: word).nodes.isEmpty, word)
        }
        for changed in [owner.replacingOccurrences(of: "Anton", with: "lead"),
                        owner.replacingOccurrences(of: "user", with: "Anton")] {
            let other = try XCTUnwrap(ChatMemoryMap(state: live(changed)))
            XCTAssertFalse(other.hasMemories)
        }
    }

    func testProjectsCannotBorrowPrivateNotesAndStaleOrMismatchedDataIsUnavailable() throws {
        let home = try XCTUnwrap(ChatMemoryMap(state: live(owner)))
        var state = try live(owner, chat: .team("t"))
        let thread = try XCTUnwrap(ChatMemoryMap(state: state))
        XCTAssertTrue(thread.hasMemories)
        XCTAssertNotEqual(home.page().selected?.id, thread.page().selected?.id)
        state.openChat = .team("p")
        XCTAssertNil(ChatMemoryMap(state: state))
        state = try live(owner, chat: .team("p"))
        let project = try XCTUnwrap(ChatMemoryMap(state: state))
        XCTAssertFalse(project.hasMemories)
        XCTAssertTrue(project.page(onlyMemories: true).nodes.isEmpty)
        state.failures = 1
        XCTAssertNil(ChatMemoryMap(state: state))
        state.failures = 0
        state.connection = .offline("Offline")
        XCTAssertNil(ChatMemoryMap(state: state))
    }

    func testPagesFollowTheVisibleWindowAndSelectionSurvivesNewerMessages() throws {
        func row(_ n: Int) -> String { #"{"id":"m\#(n)","from":"Anton","to":"user","at":\#(n),"text":"Reply"}"# }
        let rows = (1...61).map(row).joined(separator: ",")
        let first = try XCTUnwrap(ChatMemoryMap(state: live(rows))).page()
        XCTAssertEqual(first.nodes.map(\.id.messageID), ["m61", "m60", "m59", "m58", "m57", "m56"])
        XCTAssertEqual(first.selected?.number, 60)
        XCTAssertNil(first.newer)
        let choice = try XCTUnwrap(first.older)
        let next = try XCTUnwrap(ChatMemoryMap(state: live(rows + "," + row(62))))
        XCTAssertEqual(next.page(selected: choice).selected?.id.messageID, "m55")
        XCTAssertEqual(next.page(selected: choice).newer?.messageID, "m62")
        let mixed = try live([owner, row(2), row(2), #"{"from":"Anton","text":"No ID"}"#].joined(separator: ","))
        let graph = try XCTUnwrap(ChatMemoryMap(state: mixed))
        XCTAssertEqual(graph.page().nodes.map(\.id.messageID), ["m2", "one"])
        XCTAssertEqual(graph.page(onlyMemories: true).selected?.id.messageID, "one")
    }
}
