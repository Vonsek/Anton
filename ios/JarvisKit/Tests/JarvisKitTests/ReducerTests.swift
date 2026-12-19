import XCTest
@testable import JarvisKit

final class ReducerTests: XCTestCase {
    var s = AppState()

    @discardableResult
    func send(_ a: AppAction) -> [Effect] { AppReducer.reduce(&s, a) }

    func testLoadingStateGoesOnline() throws {
        XCTAssertEqual(s.connection, .connecting)
        send(.stateLoaded(try Fixture.state(), at: 0))
        XCTAssertEqual(s.connection, .online)
        XCTAssertEqual(s.rows.count, 3)
        XCTAssertEqual(s.urgentNeeds.count, 2)
    }

    func testOneMissedPollKeepsTheScreenCalm() throws {
        send(.stateLoaded(try Fixture.state(), at: 0))
        send(.stateFailed(.offline("Når inte datorn.")))
        XCTAssertEqual(s.connection, .online, "a single hiccup shows no banner")
        send(.stateFailed(.offline("Når inte datorn.")))
        XCTAssertEqual(s.connection, .offline("Når inte datorn."))
        XCTAssertNotNil(s.snapshot, "the last known chats stay on screen while offline")
        send(.stateLoaded(try Fixture.state(), at: 0))
        XCTAssertEqual(s.connection, .online)
        XCTAssertEqual(s.failures, 0)
    }

    func testFirstFailureWithNothingShownIsOfflineAtOnce() {
        send(.stateFailed(.offline("x")))
        XCTAssertEqual(s.connection, .offline("x"))
    }

    func testRefusedKeyIsShownAtOnce() throws {
        send(.stateLoaded(try Fixture.state(), at: 0))
        send(.stateFailed(.unauthorized))
        XCTAssertEqual(s.connection, .refused(JarvisError.unauthorized.message))
    }

    func testOpeningATeamChatFetchesItAndMarksItRead() throws {
        send(.stateLoaded(try Fixture.state(), at: 0))
        let effects = send(.openChat(.team("a1b2c3d4e5f6")))
        XCTAssertEqual(effects, [.fetchDetail(team: "a1b2c3d4e5f6"), .markRead(team: "a1b2c3d4e5f6")])
        XCTAssertEqual(s.snapshot?.team("a1b2c3d4e5f6")?.unread, 0)
        XCTAssertFalse(s.snapshot!.needs.contains { $0.kind == .reply && $0.team == "a1b2c3d4e5f6" })
        XCTAssertTrue(s.isLoading(.team("a1b2c3d4e5f6")))
        send(.detailLoaded(try Fixture.team(), at: 0))
        XCTAssertFalse(s.isLoading(.team("a1b2c3d4e5f6")))
        XCTAssertEqual(s.permissions(for: .team("a1b2c3d4e5f6")).count, 1)
    }

    func testOpeningJarvisMarksTheJarvisTeamRead() throws {
        send(.stateLoaded(try Fixture.state(), at: 0))
        XCTAssertEqual(send(.openChat(.jarvis)), [.markRead(team: "0f9e8d7c6b5a")])
        XCTAssertEqual(s.rows[0].unread, 0)
    }

    func testNewRepliesInAnOpenChatAreReadOnArrival() throws {
        send(.stateLoaded(try Fixture.state("state-empty"), at: 0))
        send(.openChat(.team("a1b2c3d4e5f6")))
        let effects = send(.stateLoaded(try Fixture.state(), at: 0))
        XCTAssertEqual(effects, [.markRead(team: "a1b2c3d4e5f6")])
        XCTAssertEqual(send(.stateLoaded(try Fixture.state(), at: 0)), [.markRead(team: "a1b2c3d4e5f6")],
                       "the PC still says unread until the read lands; asking again is harmless")
    }

    func testDetailForAnotherTeamIsIgnored() throws {
        send(.openChat(.team("zzz")))
        send(.detailLoaded(try Fixture.team(), at: 0))
        XCTAssertNil(s.detail)
    }

    func testClosingOnlyClosesTheChatThatIsOpen() throws {
        send(.openChat(.team("a1b2c3d4e5f6")))
        send(.detailLoaded(try Fixture.team(), at: 0))
        send(.closeChat(.jarvis))
        XCTAssertEqual(s.openChat, .team("a1b2c3d4e5f6"))
        send(.closeChat(.team("a1b2c3d4e5f6")))
        XCTAssertNil(s.openChat)
        XCTAssertNil(s.detail)
    }

    func testSentLineIsPendingUntilThePCShowsIt() throws {
        send(.stateLoaded(try Fixture.state("state-empty"), at: 0))
        send(.openChat(.jarvis))
        send(.sendStarted(.jarvis, text: "Hej Jarvis", localID: "1", at: 1_000))
        XCTAssertEqual(s.lines(for: .jarvis).map(\.isPending), [true])

        var echoed = try Fixture.state("state-empty")
        echoed.jarvis = [ChatLine(from: "user", to: "lead", text: "Hej Jarvis", at: 50)]
        send(.stateLoaded(echoed, at: 2_000))
        XCTAssertEqual(s.lines(for: .jarvis).map(\.isPending), [false])
        XCTAssertNil(s.pending[.jarvis])
    }

    func testSendingTheSameTextTwiceWaitsForTheSecondEcho() throws {
        var st = try Fixture.state("state-empty")
        st.jarvis = [ChatLine(from: "user", to: "lead", text: "ja", at: 1)]
        send(.stateLoaded(st, at: 0))
        send(.sendStarted(.jarvis, text: "ja", localID: "2", at: 1_000))
        send(.stateLoaded(st, at: 2_000))
        XCTAssertEqual(s.pending[.jarvis]?.count, 1, "the old 'ja' is not the new one")
        st.jarvis.append(ChatLine(from: "user", to: "lead", text: "ja", at: 2))
        send(.stateLoaded(st, at: 3_000))
        XCTAssertNil(s.pending[.jarvis])
    }

    private func sentLine(_ id: String?, _ text: String = "Continue") -> ChatLine {
        var line = ChatLine(from: "user", to: "lead", text: text, at: 1)
        line.id = id
        return line
    }

    func testRollingWindowReplacesAnOlderIdenticalLineAfterReconnect() throws {
        var host = try Fixture.state("state-empty")
        host.jarvis = [sentLine("old")] + (1..<40).map { sentLine("row-\($0)", "Other") }
        send(.stateLoaded(host, at: 0))
        send(.sendStarted(.jarvis, text: "Continue", localID: "pending", at: 1))
        send(.stateFailed(.offline("Unavailable")))
        send(.stateFailed(.offline("Unavailable")))
        host.jarvis.removeFirst()
        host.jarvis.append(sentLine("new"))
        send(.stateLoaded(host, at: 2))
        XCTAssertNil(s.pending[.jarvis], "A different Windows message ID replaced the old one")
        XCTAssertEqual(s.lines(for: .jarvis).filter { $0.text == "Continue" }.map(\.messageID), ["new"])
    }

    func testOneHostEchoCanOnlyResolveOneSendAcrossRefreshesAndNavigation() throws {
        var detail = try Fixture.team()
        let project = ChatID.team(detail.id)
        detail.messages = []
        send(.openChat(project))
        send(.detailLoaded(detail, at: 0))
        for id in ["first", "second"] {
            send(.sendStarted(project, text: "Continue", localID: id, at: 1))
        }
        detail.messages = [sentLine("echo1")]
        send(.detailLoaded(detail, at: 2))
        XCTAssertEqual(s.pending[project]?.map(\.localID), ["second"])
        send(.openChat(.jarvis))
        send(.openChat(project))
        send(.detailLoaded(detail, at: 3))
        XCTAssertEqual(s.pending[project]?.map(\.localID), ["second"])
        detail.messages = [sentLine("echo2")]
        send(.detailLoaded(detail, at: 4))
        XCTAssertNil(s.pending[project])
    }

    func testEditOfExistingWindowsRowCannotConfirmANewSend() throws {
        var host = try Fixture.state("state-empty")
        host.jarvis = [sentLine("existing", "Earlier text")]
        send(.stateLoaded(host, at: 0))
        send(.sendStarted(.jarvis, text: "Continue", localID: "pending", at: 1))
        host.jarvis[0].text = "Continue"
        send(.stateLoaded(host, at: 2))
        XCTAssertEqual(s.pending[.jarvis]?.map(\.localID), ["pending"])
        host.jarvis.append(sentLine("new"))
        send(.stateLoaded(host, at: 3))
        XCTAssertNil(s.pending[.jarvis])
    }

    func testHostWithoutMessageIDsStillRequiresOneEchoPerSend() throws {
        var host = try Fixture.state("state-empty")
        send(.stateLoaded(host, at: 0))
        for id in ["first", "second"] {
            send(.sendStarted(.jarvis, text: "Continue", localID: id, at: 1))
        }
        host.jarvis = [sentLine(nil)]
        send(.stateLoaded(host, at: 2))
        send(.stateLoaded(host, at: 3))
        XCTAssertEqual(s.pending[.jarvis]?.map(\.localID), ["second"])
        host.jarvis.append(sentLine(nil))
        send(.stateLoaded(host, at: 4))
        XCTAssertNil(s.pending[.jarvis])
    }

    func testAcknowledgmentFindsAnEarlierRefreshWithOrWithoutAnAssignedID() throws {
        for receipt: String? in ["host-row", nil] {
            var host = try Fixture.state("state-empty")
            send(.stateLoaded(host, at: 0))
            send(.sendStarted(.jarvis, text: "Continue", localID: "sending", at: 1, awaitingReceipt: true))
            host.jarvis = [sentLine("host-row")]
            send(.stateLoaded(host, at: 2))
            XCTAssertEqual(s.pending[.jarvis]?.map(\.localID), ["sending"])
            send(.sendAcknowledged(.jarvis, localID: "sending", messageID: receipt, at: 3))
            XCTAssertNil(s.pending[.jarvis])
            XCTAssertEqual(s.lines(for: .jarvis).map(\.id), ["host-row"])
        }
    }

    func testExactReceiptIsReservedForItsOwnSendAndCannotReturnAfterDisconnect() throws {
        var host = try Fixture.state("state-empty")
        send(.stateLoaded(host, at: 0))
        send(.sendStarted(.jarvis, text: "Continue", localID: "legacy", at: 1))
        send(.sendStarted(.jarvis, text: "Continue", localID: "precise", at: 2, awaitingReceipt: true))
        send(.sendAcknowledged(.jarvis, localID: "precise", messageID: "host-row", at: 3))
        host.jarvis = [sentLine("host-row")]
        send(.stateLoaded(host, at: 4))
        send(.stateLoaded(host, at: 5))
        XCTAssertEqual(s.pending[.jarvis]?.map(\.localID), ["legacy"])
        send(.sendStarted(.jarvis, text: "Next", localID: "delayed", at: 6, awaitingReceipt: true))
        send(.unpaired)
        send(.sendAcknowledged(.jarvis, localID: "delayed", messageID: "later", at: 7))
        XCTAssertEqual(s, AppState())
    }

    func testPendingLinesExpire() throws {
        send(.stateLoaded(try Fixture.state("state-empty"), at: 0))
        send(.sendStarted(.jarvis, text: "borta", localID: "3", at: 0))
        send(.stateLoaded(try Fixture.state("state-empty"), at: AppReducer.pendingLifetimeMs + 1))
        XCTAssertNil(s.pending[.jarvis])
    }

    func testFailedSendRemovesThePendingLine() {
        send(.sendStarted(.team("t"), text: "x", localID: "4", at: 0))
        send(.sendFailed(.team("t"), localID: "4"))
        XCTAssertEqual(s.pending[.team("t")], [])
    }

    func testTeamChatPendingReconcilesWhenDetailArrives() throws {
        send(.openChat(.team("a1b2c3d4e5f6")))
        send(.sendStarted(.team("a1b2c3d4e5f6"), text: "Gör vägarna bredare", localID: "5", at: 0))
        send(.detailLoaded(try Fixture.team(), at: 10))
        XCTAssertNil(s.pending[.team("a1b2c3d4e5f6")])
    }

    func testDecidingHidesTheApprovalEverywhere() throws {
        send(.stateLoaded(try Fixture.state(), at: 0))
        send(.openChat(.team("a1b2c3d4e5f6")))
        send(.detailLoaded(try Fixture.team(), at: 0))
        send(.decided(permissionID: "p00000000001"))
        XCTAssertFalse(s.urgentNeeds.contains { $0.kind == .approve })
        XCTAssertTrue(s.permissions(for: .team("a1b2c3d4e5f6")).isEmpty)
    }

    func testUnpairingForgetsEverything() throws {
        send(.stateLoaded(try Fixture.state(), at: 0))
        send(.openChat(.jarvis))
        send(.unpaired)
        XCTAssertEqual(s, AppState())
    }
}
