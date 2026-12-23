import Foundation
import JarvisKit
import XCTest
@testable import AntonMac

@MainActor
final class MemoryVault: LinkVault {
    var value: Pairing?
    var recoveryData: Data?
    func saveRecovery(_ data: Data?) { recoveryData = data }
    var draftTexts: [String: String] = [:]
    func saveDrafts(_ texts: [String: String]) { draftTexts = texts }
    func read() throws -> Pairing? { value }
    func save(_ link: Pairing) throws { value = link }
    func clear() throws { value = nil }
}

actor FixtureHost: HostTransport {
    var requests: [URLRequest] = []
    private var interruptStatus: Int?
    private var pendingApproval = false
    func offerApproval() { pendingApproval = true }
    private var waitAfterDecision = false
    func interruptsRespond(with status: Int) { interruptStatus = status }
    private var secondStatus = "working"
    func secondMemberWaits() { secondStatus = "waiting" }
    func holdAfterDecision() { waitAfterDecision = true }
    private var projectStatus = 200
    func projectResponds(with status: Int) { projectStatus = status }
    private var receipt = false
    private var ownRow = false
    func acknowledgeWithMessageID() { receipt = true }
    func includeEditedMacMessage() { ownRow = true }
    private var dropNext = false
    func loseNextAnswer() { dropNext = true }
    private var quotedUpload = false
    func includeQuotedUpload() { quotedUpload = true }
    private var echoUpload = false
    func includeUploadedMessage() { echoUpload = true }
    private var historyResponse = ""
    func sendHistory(_ json: String) { historyResponse = json }
    private var code = 200
    private var unread = 0
    private var precise = true
    func emulateOlderHost() { precise = false }
    func setUnread(_ count: Int) { unread = count }
    private var gate: CheckedContinuation<Void, Never>?
    private var delayed = false
    func respond(with status: Int) { code = status }
    func holdNextResponse() { delayed = true }
    func releaseResponse() { gate?.resume(); gate = nil }
    var waiting: Bool { gate != nil }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        requests.append(request)
        if delayed {
            delayed = false
            await withCheckedContinuation { gate = $0 }
        }
        let json: String
        switch request.url?.path {
        case "/api/state" where pendingApproval:
            json = #"{"jarvis_team":"home","teams":[{"id":"home","jarvis":true},{"id":"p","name":"Atlas","launched":true}],"needs":[{"kind":"approve","team":"home","perm":{"id":"decision","team":"home","tool":"test"}}],"jarvis":[]}"#
        case "/api/state" where receipt && !echoUpload:
            let local = ownRow ? #",{"id":"mac-row","from":"user","text":"Edited on Windows","at":70}"# : ""
            json = #"{"jarvis_team":"home","teams":[{"id":"home","jarvis":true},{"id":"p","name":"Atlas","launched":true}],"jarvis":[{"id":"other","from":"user","text":"Same message","at":70}\#(local)]}"#
        case "/api/state":
            json = #"{"first_name":"Alex","jarvis_team":"home","supports_read_through":\#(precise),"teams":[{"id":"home","jarvis":true},{"id":"p","name":"Atlas","launched":true,"unread":\#(unread)}],"jarvis":[{"id":"l1","from":"user","text":"Hello","at":55}]}"#
        case "/api/team":
            if projectStatus != 200 { return (projectStatus, Data()) }
            if interruptStatus != nil {
                json = #"{"id":"p","name":"Atlas","launched":true,"members":[{"id":"first","status":"working"},{"id":"idle","status":"idle"},{"id":"second","status":"\#(secondStatus)"}]}"#
                break
            }
            if receipt && ownRow {
                json = #"{"id":"p","name":"Atlas","launched":true,"messages":[{"id":"upload1","from":"user","to":"lead","text":"See note\nBifogad fil: uploads/p/note.txt","at":77},{"id":"mac-row","from":"user","to":"lead","text":"Edited on Windows","at":77}]}"#
                break
            }
            if quotedUpload {
                json = #"{"id":"p","name":"Atlas","launched":true,"messages":[{"id":"l2","from":"lead","to":"user","text":"Ready","at":66},{"id":"quoted1","from":"user","to":"lead","text":"> Ready\nBifogad fil: uploads/p/note.txt","at":77}]}"#
                break
            }
            if echoUpload {
                json = #"{"id":"p","name":"Atlas","launched":true,"messages":[{"id":"upload1","from":"user","to":"lead","text":"See note\nBifogad fil: uploads/p/note.txt","at":77}]}"#
                break
            }
            json = #"{"id":"p","name":"Atlas","launched":true,"messages":[{"id":"l2","from":"lead","to":"user","text":"Ready","at":66}]}"#
        case "/api/history":
            json = historyResponse
        case "/api/say" where dropNext:
            dropNext = false
            throw URLError(.networkConnectionLost)
        case "/api/say" where receipt:
            json = #"{"ok":true,"message_id":"mac-row"}"#
        case "/api/interrupt":
            if let status = interruptStatus {
                interruptStatus = 200
                if status != 200 { return (status, Data()) }
            }
            json = #"{"ok":true}"#
        case "/api/decide":
            pendingApproval = false
            if waitAfterDecision { delayed = true; waitAfterDecision = false }
            json = #"{"ok":true}"#
        case "/api/upload":
            json = #"{"ok":true,"path":"uploads/p/note.txt"}"#
        default:
            json = #"{"ok":true}"#
        }
        return (code, Data(json.utf8))
    }
}

final class WorkspaceTests: XCTestCase {
    let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)

    @MainActor
    func testDirectHistoryRetainsEqualTimeRowsAndDraftUntilReturningLive() async {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        model.draft.text = "Keep this draft"
        await host.sendHistory(#"{"team":"home","messages":[{"id":"a","from":"lead","to":"user","text":"Earlier","at":55},{"id":"l1","from":"user","to":"lead","text":"Hello","at":55}]}"#)
        await model.earlier()
        let requests = await host.requests.filter { $0.url?.path == "/api/history" }
        XCTAssertEqual(requests.last?.url?.query, "team=home&until=l1")
        XCTAssertEqual(model.lines.map(\.id), ["a", "l1"])
        XCTAssertNil(model.latestReplyID)
        await model.refresh()
        XCTAssertEqual(model.lines.map(\.id), ["a", "l1"])
        XCTAssertEqual(model.draft.text, "Keep this draft")
        model.showLatest()
        XCTAssertEqual(model.lines.map(\.id), ["l1"])
        XCTAssertEqual(model.draft.text, "Keep this draft")
    }

    @MainActor
    func testProjectHistoryIsBoundToTheMemberAndExactBoundary() async {
        let host = FixtureHost()
        await host.setUnread(2)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        let valid = #"{"team":"p","messages":[{"id":"e","from":"user","to":"lead","text":"Before","at":60},{"id":"l2","from":"lead","to":"user","text":"Ready","at":66}]}"#
        for wrong in [
            valid.replacingOccurrences(of: #""team":"p""#, with: #""team":"other""#),
            valid.replacingOccurrences(of: "l2", with: "l3"),
            valid.replacingOccurrences(of: #""id":"e""#, with: #""id":"l2""#),
            valid.replacingOccurrences(of: #""from":"user""#, with: #""from":"worker""#),
        ] {
            await host.sendHistory(wrong)
            await model.earlier()
            XCTAssertEqual(model.lines.map(\.id), ["l2"])
            XCTAssertNotNil(model.alert)
            model.alert = nil
        }
        await host.sendHistory(valid)
        await model.earlier()
        XCTAssertNil(model.alert)
        XCTAssertEqual(model.lines.map(\.id), ["e", "l2"])
        await model.readVisible("l2", in: .team("p"))
        let whileReading = await host.requests.filter { $0.url?.path == "/api/read" }
        XCTAssertTrue(whileReading.isEmpty)
        model.showLatest()
        await model.readVisible("l2", in: .team("p"))
        let afterReturning = await host.requests.filter { $0.url?.path == "/api/read" }
        XCTAssertEqual(afterReturning.count, 1)
    }

    @MainActor
    func testDelayedPageCannotReplaceAnotherProject() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await host.sendHistory(#"{"team":"home","messages":[{"id":"old","from":"lead","to":"user","at":40},{"id":"l1","from":"user","to":"lead","at":55}]}"#)
        await host.holdNextResponse()
        let request = Task { await model.earlier() }
        for _ in 0..<200 {
            if await host.waiting { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let waiting = await host.waiting
        await model.earlier()
        await model.open(.team("p"))
        await host.releaseResponse()
        await request.value
        let sent = await host.requests.filter { $0.url?.path == "/api/history" }
        XCTAssertTrue(waiting)
        XCTAssertEqual(sent.count, 1)
        XCTAssertEqual(model.lines.map(\.id), ["l2"])
        XCTAssertNil(model.alert)
    }

    func testOwnerChatFollowsTheConfiguredProjectLead() throws {
        let reply = """
        {"id":"p","members":[{"name":"Riley","lead":true}],"messages":[
          {"id":"m1","from":"user","to":"Riley","text":"First","at":1},
          {"id":"m2","from":"Riley","to":"team","text":"Internal","at":2},
          {"id":"m3","from":"Riley","to":"user","text":"Reply","at":3},
          {"id":"m4","from":"user","to":"lead","text":"Second","at":4}]}
        """
        let detail = try JSONDecoder().decode(TeamDetail.self, from: Data(reply.utf8))
        let lines = Present.lines(for: .team("p"), state: nil, detail: detail)
        XCTAssertEqual(lines.map(\.text), ["First", "Reply", "Second"])
    }

    @MainActor
    func testProjectFailuresSurviveSuccessfulDashboardPolls() async {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        model.draft.text = "Keep this draft"
        await host.projectResponds(with: 503)
        await model.refresh()
        XCTAssertTrue(model.online, "A single failed poll should not flicker")
        await model.refresh()
        XCTAssertEqual(model.state.failures, 2)
        XCTAssertFalse(model.online)
        XCTAssertFalse(model.canSend)
        XCTAssertEqual(model.lines.last?.text, "Ready")
        await host.projectResponds(with: 200)
        await model.refresh()
        XCTAssertTrue(model.online && model.canSend)
        XCTAssertEqual(model.state.failures, 0)
        XCTAssertEqual(model.draft.text, "Keep this draft")
    }

    @MainActor
    func testWindowsUploadEchoReplacesTheOptimisticMessage() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try Data("Fixture".utf8).write(to: file)
        addTeardownBlock { try FileManager.default.removeItem(at: file) }
        model.draft.file = file
        model.draft.text = "See note"
        await model.send()
        XCTAssertNil(model.alert)
        XCTAssertEqual(model.lines.filter(\.isPending).count, 1)
        await host.includeUploadedMessage()
        await model.refresh()
        XCTAssertEqual(model.lines.filter(\.isMine).map(\.messageID), ["upload1"])
        XCTAssertTrue(model.state.pending[.team("p"), default: []].isEmpty)
    }

    @MainActor
    func testQuotedAttachmentWithoutTypedBodyMatchesWindowsEcho() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try Data("Fixture".utf8).write(to: file)
        addTeardownBlock { try FileManager.default.removeItem(at: file) }
        model.draft.reply = try XCTUnwrap(model.lines.last)
        model.draft.file = file
        XCTAssertTrue(model.canSend)
        await model.send()
        XCTAssertNil(model.alert)
        XCTAssertEqual(model.lines.filter(\.isPending).count, 1)
        await host.includeQuotedUpload()
        await model.refresh()
        XCTAssertEqual(model.lines.filter(\.isMine).map(\.messageID), ["quoted1"])
        XCTAssertTrue(model.state.pending[.team("p"), default: []].isEmpty)
        let requests = await host.requests
        XCTAssertEqual(requests.filter { $0.url?.path == "/api/upload" }.count, 1)
        XCTAssertEqual(requests.filter { $0.url?.path == "/api/say" }.count, 1)
    }

    @MainActor
    func testSameTextOnAnotherDeviceCannotAcknowledgeThisSendBeforeOrAfterTheReceipt() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        model.draft.text = "Same message"
        await host.acknowledgeWithMessageID()
        await host.holdNextResponse()
        let sending = Task { await model.send() }
        for _ in 0..<200 {
            if await host.waiting { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let waiting = await host.waiting
        var inFlight = model.state
        await model.refresh()
        await host.releaseResponse()
        await sending.value
        XCTAssertTrue(waiting)
        // Apply the other device's snapshot to the state captured before /say
        // returned. This also exercises callers that poll during a send.
        let local = try XCTUnwrap(inFlight.pending[.jarvis]?.first)
        let beforeEcho = try XCTUnwrap(model.state.snapshot)
        XCTAssertEqual(beforeEcho.jarvis.map(\.id), ["other"])
        _ = AppReducer.reduce(&inFlight, .stateLoaded(beforeEcho, at: local.sentAt + 1), automaticReads: false)
        XCTAssertEqual(inFlight.pending[.jarvis]?.map(\.localID), [local.localID])
        XCTAssertEqual(model.state.pending[.jarvis]?.map(\.localID), [local.localID])
        await host.includeEditedMacMessage()
        await model.refresh()
        XCTAssertTrue(model.state.pending[.jarvis, default: []].isEmpty)
        XCTAssertEqual(model.lines.map(\.id), ["other", "mac-row"])
        let sends = await host.requests.filter { $0.url?.path == "/api/say" }
        XCTAssertEqual(sends.count, 1)
    }

    @MainActor
    func testProjectReceiptFollowsTheUploadedMessageEvenAfterAnEdit() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try Data("Fixture".utf8).write(to: file)
        addTeardownBlock { try FileManager.default.removeItem(at: file) }
        model.draft.file = file
        model.draft.text = "See note"
        await host.acknowledgeWithMessageID()
        await host.includeUploadedMessage()
        await model.send()
        XCTAssertNil(model.alert)
        XCTAssertEqual(model.lines.filter(\.isPending).count, 1)
        await model.open(.jarvis)
        await host.includeEditedMacMessage()
        await model.open(.team("p"))
        XCTAssertEqual(model.lines.map(\.id), ["upload1", "mac-row"])
        XCTAssertTrue(model.state.pending[.team("p"), default: []].isEmpty)
        let requests = await host.requests
        XCTAssertEqual(requests.filter { $0.url?.path == "/api/upload" }.count, 1)
        XCTAssertEqual(requests.filter { $0.url?.path == "/api/say" }.count, 1)
    }

    @MainActor
    func testLostMessageAcknowledgmentCanBeRetriedWithoutAnotherUploadOrBubble() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try Data("Fixture".utf8).write(to: file)
        addTeardownBlock { try FileManager.default.removeItem(at: file) }
        model.draft.file = file
        model.draft.text = "See note"
        await host.loseNextAnswer()
        await model.send()
        XCTAssertNotNil(model.alert)
        XCTAssertEqual(model.draft.file, file)
        XCTAssertEqual(model.draft.text, "See note")
        await host.includeUploadedMessage()
        await model.refresh()
        XCTAssertEqual(model.lines.filter(\.isMine).count, 1)
        await model.send()
        let requests = await host.requests
        let sent = requests.filter { $0.url?.path == "/api/say" }
        XCTAssertEqual(sent.count, 2)
        XCTAssertEqual(requests.filter { $0.url?.path == "/api/upload" }.count, 1)
        let keys = sent.compactMap { $0.value(forHTTPHeaderField: "Idempotency-Key") }
        XCTAssertEqual(keys.count, 2)
        XCTAssertEqual(Set(keys).count, 1)
        XCTAssertTrue(model.state.pending[.team("p"), default: []].isEmpty)
        XCTAssertFalse(model.draft.hasContent)
        XCTAssertNil(model.alert)
    }

    @MainActor
    func testNewAndChangedDraftsUseDistinctDeliveryIdentifiers() async {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await host.loseNextAnswer()
        for text in ["Old", "New", "New"] {
            model.draft.text = text
            await model.send()
        }
        let sent = await host.requests.filter { $0.url?.path == "/api/say" }
        let keys = sent.compactMap { $0.value(forHTTPHeaderField: "Idempotency-Key") }
        XCTAssertEqual(sent.count, 3)
        XCTAssertEqual(Set(keys).count, 3)
    }

    @MainActor
    func testInvalidHostNeverReceivesCredentials() async {
        let host = FixtureHost()
        let vault = MemoryVault()
        let model = Workspace(vault: vault, transport: host)
        await model.pair("http://pc.example.test/?k=" + String(repeating: "a", count: 64))
        let requests = await host.requests
        XCTAssertTrue(requests.isEmpty)
        XCTAssertNil(vault.value)
        XCTAssertFalse(model.paired)
    }

    @MainActor
    func testRefusalWhileConnectingDoesNotReplaceSavedLink() async {
        let host = FixtureHost()
        let vault = MemoryVault()
        let model = Workspace(vault: vault, transport: host)
        await host.respond(with: 401)
        await model.pair(link)
        XCTAssertNil(vault.value)
        XCTAssertFalse(model.paired)
        XCTAssertNotNil(model.alert)
    }

    @MainActor
    func testOpeningAProjectDoesNotReadRepliesBeforeTheyAreVisible() async throws {
        let host = FixtureHost()
        await host.setUnread(1)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        await model.refresh()
        XCTAssertEqual(model.lines.last?.messageID, "l2")
        XCTAssertEqual(model.state.snapshot?.team("p")?.unread, 1)
        let requests = await host.requests
        XCTAssertFalse(requests.contains { $0.url?.path == "/api/read" },
                       "Background polling is not evidence that the conversation was visible")
        await model.readVisible("l2", in: .jarvis)
        await model.readVisible("l1", in: .team("p"))
        let mismatched = await host.requests
        XCTAssertFalse(mismatched.contains { $0.url?.path == "/api/read" })
        await model.readVisible("l2", in: .team("p"))
        await model.readVisible("l2", in: .team("p"))
        let after = await host.requests
        let sent = after.filter { $0.url?.path == "/api/read" }
        XCTAssertEqual(sent.count, 1)
        let bytes = try XCTUnwrap(sent.first?.httpBody)
        XCTAssertEqual(try JSONDecoder().decode([String:String].self, from: bytes), ["team":"p", "through":"l2"])
    }

    @MainActor
    func testOldHostCannotMistakeVisibleRowForAllReplies() async {
        let host = FixtureHost()
        await host.emulateOlderHost()
        await host.setUnread(1)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        await model.readVisible("l2", in: .team("p"))
        let requests = await host.requests
        XCTAssertFalse(requests.contains { $0.url?.path == "/api/read" })
    }

    @MainActor
    func testOneHostOwnsTheConversationAndEachProjectKeepsItsDraft() async throws {
        let host = FixtureHost()
        let vault = MemoryVault()
        let model = Workspace(vault: vault, transport: host)
        await model.pair(link)
        XCTAssertEqual(model.state.rows.map(\.name), ["Anton", "Atlas"])
        XCTAssertEqual(model.lines.map(\.text), ["Hello"])
        XCTAssertEqual(vault.value?.baseURL.host, "pc.example.test")
        model.draft.text = "Private draft"
        await model.open(.team("p"))
        XCTAssertEqual(model.lines.map(\.text), ["Ready"])
        XCTAssertTrue(model.draft.text.isEmpty)
        model.draft.text = "Project note"
        await model.send()
        let requests = await host.requests
        let sent = try XCTUnwrap(requests.first(where: { $0.url?.path == "/api/say" }))
        let body = try JSONDecoder().decode([String:String].self, from: XCTUnwrap(sent.httpBody))
        XCTAssertEqual(body, ["text":"Project note","team":"p","to":"lead"])
        XCTAssertTrue(model.draft.text.isEmpty)
        await model.open(.jarvis)
        XCTAssertEqual(model.draft.text, "Private draft")
        XCTAssertTrue(requests.allSatisfy { $0.value(forHTTPHeaderField: API.keyHeader) == vault.value?.key })
        XCTAssertFalse(requests.contains { $0.url?.absoluteString.contains("?k=") == true })
    }

    @MainActor
    func testDisconnectDiscardsStaleResponseAndLocalDrafts() async throws {
        let host = FixtureHost()
        let vault = MemoryVault()
        let model = Workspace(vault: vault, transport: host)
        await model.pair(link)
        model.draft.text = "Discard this"
        await host.holdNextResponse()
        let poll = Task { await model.refresh() }
        for _ in 0..<200 {
            if await host.waiting { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let waiting = await host.waiting
        model.disconnect()
        await host.releaseResponse()
        await poll.value
        XCTAssertTrue(waiting)
        XCTAssertNil(model.state.snapshot)
        XCTAssertNil(vault.value)
        XCTAssertTrue(model.draft.text.isEmpty)
        XCTAssertFalse(model.paired)
    }

    @MainActor
    func testStopAlsoReachesAnAgentThatWaitsForApproval() async {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        await host.interruptsRespond(with: 200)
        await host.secondMemberWaits()
        let shown = model.stopTarget
        await model.open(.jarvis)
        await model.stopWork(shown)
        let late = await host.requests.filter { $0.url?.path == "/api/interrupt" }
        XCTAssertTrue(late.isEmpty, "the button belonged to another chat")
        await model.open(.team("p"))
        await model.stopWork(model.stopTarget)
        let stopped = await host.requests.filter { $0.url?.path == "/api/interrupt" }
        XCTAssertEqual(stopped.count, 2)
    }

    @MainActor
    func testStopReachesEveryBusyMemberAndKeepsTheFirstFailureVisible() async throws {
        for status in [409, 401] {
            let host = FixtureHost()
            let model = Workspace(vault: MemoryVault(), transport: host)
            await model.pair(link)
            await model.open(.team("p"))
            await host.interruptsRespond(with: status)
            await model.stopWork()
            let requests = await host.requests.filter { $0.url?.path == "/api/interrupt" }
            let members = try requests.map { request -> String in
                let body = try XCTUnwrap(request.httpBody)
                return try XCTUnwrap(JSONDecoder().decode([String: String].self, from: body)["member"])
            }
            XCTAssertEqual(members, status == 401 ? ["first"] : ["first", "second"])
            XCTAssertTrue(model.paired)
            XCTAssertNil(model.refusal, "the next answer shows that the link still works")
            XCTAssertNotNil(model.alert)
            XCTAssertFalse(model.working)
        }
    }

    @MainActor
    func testNavigationDuringDecisionRefreshLoadsTheFinalConversationBeforeUnlocking() async throws {
        for destination in [ChatID.team("p"), .jarvis] {
            let host = FixtureHost()
            let model = Workspace(vault: MemoryVault(), transport: host)
            await host.offerApproval()
            await model.pair(link)
            let permission = try XCTUnwrap(model.state.urgentNeeds.first?.permission)
            await host.holdAfterDecision()
            let action = Task { await model.perform { $0.decide(permission: permission.id, allow: true) } }
            for _ in 0..<200 {
                if await host.waiting { break }
                try await Task.sleep(for: .milliseconds(5))
            }
            let waiting = await host.waiting
            await model.open(.team("p"))
            if destination == .jarvis { await model.open(.jarvis) }
            XCTAssertTrue(model.working)
            await host.releaseResponse()
            await action.value
            XCTAssertTrue(waiting)
            XCTAssertFalse(model.working)
            XCTAssertEqual(model.chat, destination)
            XCTAssertFalse(model.state.isLoading(destination))
            XCTAssertTrue(model.state.urgentNeeds.isEmpty)
            XCTAssertEqual(model.lines.map(\.id), destination == .jarvis ? ["l1"] : ["l2"])
            let decisions = await host.requests.filter { $0.url?.path == "/api/decide" }
            XCTAssertEqual(decisions.count, 1)
        }
    }

    @MainActor
    func testDecisionRemainsLockedWhileRefreshingAfterAcknowledgment() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await host.holdAfterDecision()
        let first = Task { await model.perform { $0.decide(permission: "request", allow: true) } }
        for _ in 0..<200 {
            if await host.waiting { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let waiting = await host.waiting
        let busy = model.working
        await model.perform { $0.decide(permission: "request", allow: false) }
        await host.releaseResponse()
        await first.value
        let writes = await host.requests.filter { $0.url?.path == "/api/decide" }
        XCTAssertTrue(waiting)
        XCTAssertTrue(busy)
        XCTAssertEqual(writes.count, 1)
        XCTAssertFalse(model.working)
    }

    @MainActor
    func testFailureKeepsTheDraftAndDoesNotRetryAWritingAction() async {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        model.draft.text = "Check once"
        await host.respond(with: 500)
        await model.send()
        await model.refresh()
        let requests = await host.requests
        XCTAssertEqual(requests.filter { $0.url?.path == "/api/say" }.count, 1)
        XCTAssertEqual(model.draft.text, "Check once")
        XCTAssertTrue(model.state.pending[.jarvis, default: []].isEmpty)
        await host.respond(with: 401)
        await model.refresh()
        XCTAssertNotNil(model.refusal)
        XCTAssertEqual(model.draft.text, "Check once")
    }

    @MainActor
    func testEditUsesRevisionFromWindows() async throws {
        let host = FixtureHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        model.edit(try XCTUnwrap(model.lines.first))
        model.draft.text = "Edited here"
        await model.send()
        let requests = await host.requests
        let edit = try XCTUnwrap(requests.first(where: { $0.url?.path == "/api/edit" }))
        let body = try JSONDecoder().decode([String:String].self, from: XCTUnwrap(edit.httpBody))
        XCTAssertEqual(body, ["team":"jarvis","expected":"Hello","text":"Edited here","id":"l1"])
        XCTAssertFalse(requests.contains { $0.url?.path == "/api/say" })
    }
}
