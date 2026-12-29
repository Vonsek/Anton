import AppKit
import JarvisKit
import SwiftUI
import XCTest
@testable import AntonMac

private actor InterruptionHost: HostTransport {
    var needs: [String]
    init(_ needs: [String]) { self.needs = needs }

    private(set) var requests: [URLRequest] = []
    private var gate: CheckedContinuation<Void, Never>?
    private var delayed = false
    private var response = 200
    private var dashboardAvailable = true
    private var loseReceipt = false
    func loseNextReceiptAndStatus() { loseReceipt = true }
    func restoreDashboard() { dashboardAvailable = true }
    private var workers = "[]"
    private var teamStatus = 200
    func respondToTeam(with status: Int) { teamStatus = status }
    func failProjectWorker(at: Int64) {
        workers = #"[{"id":"w","name":"Writer","status":"error","at":\#(at)}]"#
    }
    func pauseProjectWorker(at: Int64) {
        workers = #"[{"id":"w","name":"Writer","status":"paused","at":\#(at)}]"#
    }
    func present(_ next: [String]) { needs = next }
    func respond(with status: Int) { response = status }
    func holdNextRetry() { delayed = true }
    func release() { gate?.resume(); gate = nil }
    var waiting: Bool { gate != nil }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        if request.url?.path == "/api/retry" {
            requests.append(request)
            if loseReceipt {
                loseReceipt = false
                dashboardAvailable = false
                needs = []
                throw URLError(.timedOut)
            }
            if delayed {
                delayed = false
                await withCheckedContinuation { gate = $0 }
            }
            return (response, Data(#"{"ok":true}"#.utf8))
        }
        if request.url?.path == "/api/team" {
            guard teamStatus == 200 else { return (teamStatus, Data()) }
            return (200, Data(#"{"id":"p","name":"Atlas","launched":true,"members":\#(workers)}"#.utf8))
        }
        guard request.url?.path == "/api/state" else { return (404, Data()) }
        guard dashboardAvailable else { return (503, Data()) }
        let state = """
        {"jarvis_team":"home","teams":[{"id":"home","jarvis":true,"name":"Anton","launched":true},
         {"id":"p","name":"Atlas","launched":true}],"needs":[\(needs.joined(separator: ","))],
         "jarvis":[{"id":"q","from":"user","text":"Check the draft","at":55}]}
        """
        return (200, Data(state.utf8))
    }
}

final class InterruptionTests: XCTestCase {
    private struct Resume: Decodable { let member: String; let at: Int64; let paused: Bool }
    private let link = "https://pc.example.test/?k=" + String(repeating: "a", count: 64)
    private let direct = #"{"kind":"fix","team":"home","team_name":"Internal","member":"m","member_name":"Reviewer","detail":"Internal failure","at":1200}"#
    private let project = #"{"kind":"fix","team":"p","team_name":"Atlas","member":"w","member_name":"Writer","detail":"Project failure","at":1400}"#

    @MainActor
    func testPauseAndErrorAtTheSameTimeCannotUseEachOthersButton() async throws {
        let paused = direct.replacingOccurrences(of: #""fix""#, with: #""paused""#)
        let host = InterruptionHost([direct])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let failure = try XCTUnwrap(model.directInterruption)
        await host.present([paused])
        await model.refresh()
        let pause = try XCTUnwrap(model.directInterruption)
        XCTAssertNotEqual(pause, failure)
        XCTAssertEqual(pause.actionTitle, "Continue")
        XCTAssertEqual(failure.actionTitle, "Try again")
        XCTAssertEqual(model.chatsNeedingAttention, [.jarvis])
        await model.retry(failure)
        let stale = await host.requests
        XCTAssertTrue(stale.isEmpty)
        await model.retry(pause)
        await model.retry(pause)
        let writes = await host.requests
        XCTAssertEqual(writes.count, 1)
        let body = try JSONDecoder().decode(Resume.self, from: XCTUnwrap(writes.first?.httpBody))
        XCTAssertEqual(body.member, "m")
        XCTAssertEqual(body.at, 1200)
        XCTAssertTrue(body.paused)
        XCTAssertNil(model.directInterruption)
        await host.present([direct])
        await model.refresh()
        XCTAssertEqual(model.directInterruption, failure, "Resuming a pause must not hide an error")
    }

    @MainActor
    func testMissingReceiptAndMissedPollBlockCachedRetriesUntilStatusReturns() async throws {
        for kind in ["fix", "paused"] {
            let need = direct.replacingOccurrences(of: "fix", with: kind)
            let host = InterruptionHost([need])
            let model = Workspace(vault: MemoryVault(), transport: host)
            await model.pair(link)
            let original = try XCTUnwrap(model.directInterruption)
            await host.respond(with: 400)
            await model.retry(original)
            XCTAssertTrue(model.canRetry, "A fresh read still shows the refused retry")
            XCTAssertEqual(model.directInterruption, original)
            await host.respond(with: 200)
            await host.loseNextReceiptAndStatus()
            await model.retry(original)
            XCTAssertTrue(model.online)
            XCTAssertEqual(model.state.failures, 1)
            XCTAssertFalse(model.canRetry)
            await model.retry(original)
            await model.retryListed(original)
            let stale = await host.requests
            XCTAssertEqual(stale.count, 2)
            await host.restoreDashboard()
            await model.refresh()
            XCTAssertNil(model.directInterruption)
            await host.present([need.replacingOccurrences(of: "1200", with: "1215")])
            await model.refresh()
            let current = try XCTUnwrap(model.directInterruption)
            XCTAssertNotEqual(current, original)
            XCTAssertTrue(model.canRetry)
            await model.retry(current)
            let final = await host.requests
            XCTAssertEqual(final.count, 3)
        }
    }

    @MainActor
    func testProjectRetryWaitsForBothTheDashboardAndTheMember() async throws {
        let host = InterruptionHost([])
        await host.failProjectWorker(at: 1400)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        let error = try XCTUnwrap(model.projectFailure(for: "w"))
        await host.respondToTeam(with: 503)
        await model.refresh()
        XCTAssertTrue(model.online)
        XCTAssertFalse(model.canRetry)
        await model.retryProjectFailure(error)
        await host.respondToTeam(with: 200)
        await host.pauseProjectWorker(at: 1400)
        await host.present([project.replacingOccurrences(of: "fix", with: "paused")])
        await model.refresh()
        let pause = try XCTUnwrap(model.projectPause(for: "w"))
        await host.respondToTeam(with: 503)
        await model.refresh()
        XCTAssertTrue(model.online)
        XCTAssertFalse(model.canRetry)
        await model.resumeProjectPause(pause)
        await host.respondToTeam(with: 401)
        await model.refresh()
        await host.respondToTeam(with: 200)
        await model.pair("https://pc.example.test/?k=" + String(repeating: "b", count: 64))
        XCTAssertTrue(model.online)
        XCTAssertNil(model.projectPause(for: "w"))
        await model.refresh()
        let renewed = try XCTUnwrap(model.projectPause(for: "w"))
        await model.resumeProjectPause(renewed)
        let writes = await host.requests
        XCTAssertEqual(writes.count, 1)
        let body = try JSONDecoder().decode(Resume.self, from: XCTUnwrap(writes.first?.httpBody))
        XCTAssertTrue(body.paused)
    }

    @MainActor
    func testProjectRetryStaysWithThePresentedErrorAndComputer() async throws {
        let host = InterruptionHost([])
        await host.failProjectWorker(at: 1400)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        let original = try XCTUnwrap(model.projectFailure(for: "w"))
        await model.open(.jarvis)
        await model.retryProjectFailure(original)
        await model.open(.team("p"))
        await host.pauseProjectWorker(at: 1400)
        await model.refresh()
        await model.retryProjectFailure(original)
        await host.failProjectWorker(at: 1415)
        await model.refresh()
        await model.retryProjectFailure(original)
        let newer = try XCTUnwrap(model.projectFailure(for: "w"))
        model.disconnect()
        await model.pair(link.replacingOccurrences(of: "pc.", with: "other."))
        await model.open(.team("p"))
        await model.retryProjectFailure(newer)
        let stale = await host.requests
        XCTAssertTrue(stale.isEmpty)
        let current = try XCTUnwrap(model.projectFailure(for: "w"))
        await model.retryProjectFailure(current)
        let writes = await host.requests
        XCTAssertEqual(writes.count, 1)
        struct Retry: Decodable { let member: String; let at: Int64; let paused: Bool? }
        let body = try JSONDecoder().decode(Retry.self, from: XCTUnwrap(writes.first?.httpBody))
        XCTAssertEqual(body.member, "w")
        XCTAssertEqual(body.at, 1415)
        XCTAssertNil(body.paused)
    }

    @MainActor
    func testProjectRetryWaitsForMemberDetailFromTheRenewedConnection() async throws {
        let host = InterruptionHost([])
        await host.failProjectWorker(at: 1400)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        let original = try XCTUnwrap(model.projectFailure(for: "w"))
        await host.respondToTeam(with: 401)
        await model.refresh()
        XCTAssertNotNil(model.refusal)
        await host.respondToTeam(with: 200)
        await model.pair("https://pc.example.test/?k=" + String(repeating: "b", count: 64))
        XCTAssertEqual(model.chat, .team("p"))
        XCTAssertTrue(model.online)
        XCTAssertNil(model.projectFailure(for: "w"))
        await model.refresh()
        let current = try XCTUnwrap(model.projectFailure(for: "w"))
        XCTAssertNotEqual(current, original)
        await model.retryProjectFailure(original)
        let stale = await host.requests
        XCTAssertTrue(stale.isEmpty)
    }

    @MainActor
    func testProjectPauseRequiresAMatchingCardAndCurrentMember() async throws {
        let host = InterruptionHost([])
        await host.pauseProjectWorker(at: 1400)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        XCTAssertEqual(model.state.detail?.members.first?.status, "paused")
        XCTAssertNil(model.projectPause(for: "w"), "A pause can be the lead's to resume")
        await host.present([project.replacingOccurrences(of: #""fix""#, with: #""paused""#)])
        await model.refresh()
        let pause = try XCTUnwrap(model.projectPause(for: "w"))
        await host.pauseProjectWorker(at: 1500)
        await model.refresh()
        XCTAssertNil(model.projectPause(for: "w"))
        await model.resumeProjectPause(pause)
        let writes = await host.requests
        XCTAssertTrue(writes.isEmpty)
    }

    @MainActor
    func testListedPauseCanOnlyResumeWhileTheHostStillOffersThatCard() async throws {
        let paused = project.replacingOccurrences(of: #""fix""#, with: #""paused""#)
        let host = InterruptionHost([paused])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertNil(model.directInterruption)
        XCTAssertEqual(model.chatsNeedingAttention, [.team("p")])
        let need = try XCTUnwrap(model.state.urgentNeeds.first)
        let pause = try XCTUnwrap(model.listedInterruption(for: need))
        await host.present([])
        await model.refresh()
        await model.retryListed(pause)
        let stale = await host.requests
        XCTAssertTrue(stale.isEmpty)
        XCTAssertTrue(model.chatsNeedingAttention.isEmpty)
        await host.present([paused.replacingOccurrences(of: "1400", with: "1500")])
        await model.refresh()
        await model.retryListed(pause)
        let latest = try XCTUnwrap(model.state.urgentNeeds.first)
        let current = try XCTUnwrap(model.listedInterruption(for: latest))
        await model.retryListed(current)
        let writes = await host.requests
        XCTAssertEqual(writes.count, 1)
        let body = try JSONDecoder().decode(Resume.self, from: XCTUnwrap(writes.first?.httpBody))
        XCTAssertEqual(body.member, "w")
        XCTAssertEqual(body.at, 1500)
        XCTAssertTrue(body.paused)
    }

    @MainActor
    func testMainChatShowsWhyItsOwnWorkStoppedWithoutProjectOrRoleNames() async throws {
        let plain = try await render([])
        let repeated = try await render([])
        let unrelated = try await render([project])
        let interrupted = try await render([direct])
        let changed = direct.replacingOccurrences(of: #""team_name":"Internal""#, with: #""team_name":"Private""#)
            .replacingOccurrences(of: "Reviewer", with: "Planner")
        let other = try await render([direct.replacingOccurrences(of: "Internal failure", with: "The model limit is reached")])
        let combined = try await render([project, changed])
        XCTAssertTrue(plain == repeated, "The idle chat must render a stable frame")
        XCTAssertTrue(plain == unrelated, "A project interruption belongs in that project")
        XCTAssertTrue(plain != interrupted, "The main chat needs a way to retry interrupted work")
        XCTAssertTrue(interrupted == combined, "Team and role names must stay out of the main chat")
        XCTAssertTrue(interrupted != other, "The owner needs the real reason, not a general sentence")
        if let folder = ProcessInfo.processInfo.environment["ANTON_SCREENSHOTS"] {
            let output = URL(fileURLWithPath: folder, isDirectory: true)
            try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            try interrupted.write(to: output.appendingPathComponent("interruption.png"), options: .atomic)
        }
    }

    @MainActor
    func testRetryPinsTheErrorAndIgnoresDoubleTapAndDelayedSnapshot() async throws {
        let host = InterruptionHost([project, direct])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertEqual(model.chatsNeedingAttention, [.jarvis, .team("p")])
        let issue = try XCTUnwrap(model.directInterruption)
        model.draft.text = "A separate thought"
        await host.holdNextRetry()
        let first = Task { await model.retry(issue) }
        for _ in 0..<200 {
            if await host.waiting { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        let waiting = await host.waiting
        await model.retry(issue)
        await host.release()
        await first.value
        XCTAssertTrue(waiting)
        await model.refresh()
        await model.retry(issue)
        let writes = await host.requests
        XCTAssertEqual(writes.count, 1)
        XCTAssertEqual(writes.first?.httpMethod, "POST")
        struct Retry: Decodable { let member: String; let at: Int64 }
        let body = try JSONDecoder().decode(Retry.self, from: XCTUnwrap(writes.first?.httpBody))
        XCTAssertEqual(body.member, "m")
        XCTAssertEqual(body.at, 1200)
        XCTAssertNil(model.directInterruption)
        XCTAssertEqual(model.chatsNeedingAttention, [.team("p")])
        XCTAssertEqual(model.draft.text, "A separate thought")
        XCTAssertEqual(model.lines.map(\.text), ["Check the draft"])
        await host.present([direct.replacingOccurrences(of: "1200", with: "1800")])
        await model.refresh()
        XCTAssertNotNil(model.directInterruption)
        await model.retry(issue)
        let requests = await host.requests
        XCTAssertEqual(requests.count, 1, "An old button must not retry a later failure")
    }

    @MainActor
    func testRetryRefusesOtherChatsRepairedHostsAndIncompleteErrors() async throws {
        let host = InterruptionHost([direct])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        let issue = try XCTUnwrap(model.directInterruption)
        await model.open(.team("p"))
        XCTAssertNil(model.directInterruption)
        XCTAssertEqual(model.chatsNeedingAttention, [.jarvis])
        await model.retry(issue)
        model.disconnect()
        await model.pair(link.replacingOccurrences(of: "pc.", with: "other."))
        XCTAssertNotNil(model.directInterruption)
        await model.retry(issue)
        await host.present([#"{"kind":"fix","team":"home","member":"m"}"#,
                            #"{"kind":"fix","team":"home","member":" ","at":1200}"#])
        await model.refresh()
        XCTAssertNil(model.directInterruption)
        XCTAssertTrue(model.chatsNeedingAttention.isEmpty)
        let requests = await host.requests
        XCTAssertTrue(requests.isEmpty)
    }

    @MainActor
    func testApprovalTakesPriorityAndRejectedRetryCanBeTriedAgain() async throws {
        let approval = #"{"kind":"approve","perm":{"id":"decision","team":"home","tool":"test"}}"#
        let host = InterruptionHost([direct, approval])
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertNil(model.directInterruption)
        XCTAssertEqual(model.approval?.id, "decision")
        await host.present([direct])
        await model.refresh()
        let issue = try XCTUnwrap(model.directInterruption)
        await host.respond(with: 500)
        await model.retry(issue)
        XCTAssertNotNil(model.alert)
        XCTAssertEqual(model.directInterruption, issue)
        await host.respond(with: 200)
        await model.retry(issue)
        XCTAssertNil(model.alert)
        XCTAssertNil(model.directInterruption)
        let requests = await host.requests
        XCTAssertEqual(requests.count, 2)
    }

    @MainActor
    func testStopIsVisibleForProjectWorkersAndFollowsTheSelectedChat() async throws {
        let host = ProjectWorkHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        await model.open(.team("p"))
        let idle = try await image(model)
        await host.show(worker: true)
        await model.refresh()
        XCTAssertEqual(model.state.detail?.members.last?.status, "working")
        let working = try await image(model)
        XCTAssertTrue(idle != working, "An idle lead must not hide an active worker's Stop button")
        await model.open(.team("q"))
        XCTAssertEqual(model.state.detail?.id, "q")
        let other = try await image(model)
        XCTAssertTrue(other == idle, "The selected project is idle")
        await model.open(.team("p"))
        let restored = try await image(model)
        XCTAssertTrue(working == restored)
        if let folder = ProcessInfo.processInfo.environment["ANTON_SCREENSHOTS"] {
            let output = URL(fileURLWithPath: folder, isDirectory: true)
            try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            try working.write(to: output.appendingPathComponent("project-working.png"), options: .atomic)
        }
    }

    @MainActor
    func testApprovalWaitAloneHasNoStopButIndependentWorkStillHas() async throws {
        let host = ProjectWorkHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await host.show(worker: false, approval: true)
        await model.pair(link)
        await model.open(.team("p"))
        XCTAssertEqual(model.approval?.id, "confirm")
        let prompt = try await image(model)
        // Windows counts a waiting lead as busy. A decision has its own
        // buttons, so flipping the summary must not add Stop.
        await host.show(worker: false, approval: true, leadBusy: true)
        await model.refresh()
        let waiting = try await image(model)
        XCTAssertTrue(waiting == prompt, "A pending decision alone has nothing to interrupt")
        await host.show(worker: true, approval: true, leadBusy: true)
        await model.refresh()
        let mixed = try await image(model)
        XCTAssertTrue(mixed != waiting, "An independent working member must remain stoppable")
        await model.stopWork()
        let interrupted = await host.stopped
        XCTAssertEqual(interrupted, ["p"], "the host stops the whole team, the waiting lead too")
        XCTAssertEqual(model.approval?.id, "confirm")
        if let folder = ProcessInfo.processInfo.environment["ANTON_SCREENSHOTS"] {
            let output = URL(fileURLWithPath: folder, isDirectory: true)
            try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
            try waiting.write(to: output.appendingPathComponent("project-waiting.png"), options: .atomic)
            try mixed.write(to: output.appendingPathComponent("project-mixed.png"), options: .atomic)
        }
    }

    @MainActor
    func testStartClickRequiresTheSameStoppedProjectAndConnection() async throws {
        let host = ProjectWorkHost()
        await host.launchStatus(false)
        let model = Workspace(vault: MemoryVault(), transport: host)
        await model.pair(link)
        XCTAssertNil(model.startTarget)
        await model.open(.team("p"))
        let original = try XCTUnwrap(model.startTarget)
        await model.open(.team("q"))
        await model.startProject(original)
        await model.open(.team("p"))
        await model.startProject(original)
        let reopened = try XCTUnwrap(model.startTarget)
        await host.launchStatus(true)
        await model.refresh()
        XCTAssertNil(model.startTarget)
        await model.startProject(reopened)
        await host.launchStatus(false)
        await model.refresh()
        let beforeSwitch = try XCTUnwrap(model.startTarget)
        model.disconnect()
        await model.pair(link.replacingOccurrences(of: "pc.", with: "other."))
        await model.open(.team("p"))
        await model.startProject(beforeSwitch)
        let current = try XCTUnwrap(model.startTarget)
        await host.missNextStatus()
        await model.refresh()
        XCTAssertTrue(model.online)
        XCTAssertEqual(model.state.failures, 1)
        await model.startProject(current)
        let stale = await host.starts
        XCTAssertTrue(stale.isEmpty)
        await model.refresh()
        await model.startProject(current)
        await model.startProject(current)
        let started = await host.starts
        XCTAssertEqual(started, ["p"])
        XCTAssertNil(model.startTarget)
    }

    @MainActor
    func testStopWithoutAStartTimeRequiresTheSameVisitAndUnbrokenActivity() async throws {
        let host = ProjectWorkHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await host.show(worker: true, approval: true)
        await model.pair(link)
        await model.open(.team("p"))
        XCTAssertNil(model.activity?.startedAt)
        let original = try XCTUnwrap(model.stopTarget)
        await model.open(.team("q"))
        await model.open(.team("p"))
        let returned = try XCTUnwrap(model.stopTarget)
        XCTAssertNotEqual(original, returned)
        await model.stopWork(original)
        await host.show(worker: false, approval: true)
        await model.refresh()
        XCTAssertNil(model.stopTarget, "Approval alone is not active work")
        await model.stopWork(returned)
        await host.show(worker: true, approval: true)
        await model.refresh()
        let replacement = try XCTUnwrap(model.stopTarget)
        XCTAssertNotEqual(returned, replacement)
        await model.stopWork(returned)
        let stale = await host.stopped
        XCTAssertTrue(stale.isEmpty)
        await model.refresh()
        XCTAssertEqual(model.stopTarget, replacement, "An unchanged poll must not invalidate Stop")
        await model.stopWork(replacement)
        let deliberate = await host.stopped
        XCTAssertEqual(deliberate, ["p"], "A worker can still be stopped while the lead waits")
    }

    @MainActor
    func testMissedStatusRequiresAnExplicitStopForTheSameWork() async throws {
        let host = ProjectWorkHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await host.show(worker: true, started: 1000)
        await model.pair(link)
        await model.open(.team("p"))
        let original = try XCTUnwrap(model.stopTarget)
        await host.missNextStatus()
        await model.refresh()
        XCTAssertTrue(model.online)
        let uncertain = try XCTUnwrap(model.stopTarget)
        XCTAssertTrue(uncertain.requiresConfirmation)
        await model.stopWork(original)
        await model.stopWork(uncertain)
        let stale = await host.stopped
        XCTAssertTrue(stale.isEmpty)
        await model.stopWork(uncertain, confirmed: true)
        let deliberate = await host.stopped
        XCTAssertEqual(deliberate, ["p"])
        await host.show(worker: true, started: 2000)
        await model.refresh()
        await host.missNextStatus()
        await model.refresh()
        await model.stopWork(uncertain, confirmed: true)
        let pending = try XCTUnwrap(model.stopTarget)
        await model.open(.team("q"))
        await model.open(.team("p"))
        await host.missNextStatus()
        await model.refresh()
        await model.stopWork(pending, confirmed: true)
        let final = await host.stopped
        XCTAssertEqual(final, ["p"])
    }

    @MainActor
    func testAStopClickFromAnotherChatOrAnEarlierTurnStopsNothing() async throws {
        let host = ProjectWorkHost()
        let model = Workspace(vault: MemoryVault(), transport: host)
        await host.show(worker: true, started: 1000)
        await model.pair(link)
        await model.open(.team("p"))
        let earlier = model.stopTarget
        await model.open(.team("q"))
        await model.stopWork(earlier)
        await host.show(worker: true, started: 2000)
        await model.open(.team("p"))
        await model.stopWork(earlier)
        let stale = await host.stopped
        XCTAssertTrue(stale.isEmpty, "the button belonged to a turn that has ended")
        await model.stopWork(model.stopTarget)
        let stopped = await host.stopped
        XCTAssertEqual(stopped, ["p"])
        model.disconnect()
        await model.pair(link)
        await model.open(.team("p"))
        await model.stopWork(earlier)
        let final = await host.stopped
        XCTAssertEqual(final.count, 1)
    }

    @MainActor
    private func render(_ needs: [String]) async throws -> Data {
        _ = NSApplication.shared
        let model = Workspace(vault: MemoryVault(), transport: InterruptionHost(needs))
        await model.pair(link)
        XCTAssertEqual(model.chat, .jarvis)
        XCTAssertEqual(model.lines.map(\.text), ["Check the draft"])
        XCTAssertEqual(model.state.urgentNeeds.count, needs.count)
        return try await image(model)
    }

    @MainActor
    private func image(_ model: Workspace) async throws -> Data {
        _ = NSApplication.shared
        let box = CGRect(x: 0, y: 0, width: 485, height: 360)
        let chat = Conversation(model: model)
            .environment(\.words, Words("en"))
            .environment(\.colorScheme, .dark)
            .frame(width: box.width, height: box.height)
            .background(Palette(dark: true).surface)
        let root = NSHostingView(rootView: chat)
        let window = NSWindow(contentRect: box, styleMask: .borderless, backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: .darkAqua)
        window.contentView = root
        defer { window.contentView = nil }
        root.frame = box
        root.layoutSubtreeIfNeeded()
        // The buttons of a request wait for half a second.
        try await Task.sleep(for: .milliseconds(900))
        root.layoutSubtreeIfNeeded()
        root.displayIfNeeded()
        let bitmap = try XCTUnwrap(root.bitmapImageRepForCachingDisplay(in: box))
        root.cacheDisplay(in: box, to: bitmap)
        let png = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        XCTAssertGreaterThan(png.count, 3_000)
        return png
    }
}

/// A project lead can wait for approval while a separate member is active.
private actor ProjectWorkHost: HostTransport {
    private var launched = true
    private var missStatus = false
    private(set) var starts = [String]()
    func launchStatus(_ value: Bool) { launched = value }
    func missNextStatus() { missStatus = true }
    private var waiting = false
    private var working = false
    private var leadBusy = false
    private(set) var stopped = [String]()

    private var started: Int64?

    func show(worker: Bool, approval: Bool = false, leadBusy: Bool = false, started: Int64? = nil) {
        self.started = started
        self.working = worker
        self.waiting = approval
        self.leadBusy = leadBusy
    }

    func load(_ request: URLRequest) async throws -> (Int, Data) {
        let prompt = #"{"id":"confirm","team":"p","member":"p-lead","tool":"Preview","detail":"Open draft"}"#
        let json: String
        switch request.url?.path {
        case "/api/state":
            if missStatus {
                missStatus = false
                return (503, Data())
            }
            let approvals = waiting ? #"{"kind":"approve","perm":\#(prompt)}"# : ""
            let count = (working ? 1 : 0) + (waiting ? 1 : 0)
            json = """
            {"teams":[{"id":"home","jarvis":true},
             {"id":"p","name":"Atlas","launched":\(launched),"lead_busy":\(leadBusy),"working":\(count)},
             {"id":"q","name":"Harbor","launched":true,"lead_busy":false,"working":0}],
             "jarvis_team":"home","needs":[\(approvals)],"jarvis":[]}
            """
        case "/api/team":
            let selected = request.url?.query == "id=p"
            guard selected || request.url?.query == "id=q" else { return (404, Data()) }
            let team = selected ? "p" : "q"
            let permissions = selected && waiting ? prompt : ""
            let lead = selected && waiting ? "waiting" : "idle"
            let member = selected && working ? "working" : "idle"
            let live = started.map { #""live":{"kind":"test","key":"Running tests","started_at":\#($0)},"# } ?? ""
            json = """
            {"id":"\(team)","launched":\(!selected || launched),\(selected ? live : "")"perms":[\(permissions)],
             "members":[{"id":"\(team)-lead","lead":true,"status":"\(lead)","at":1000},
                        {"id":"\(team)-worker","lead":false,"status":"\(member)","at":1100}],
             "messages":[{"id":"question","from":"user","to":"lead","text":"Check the draft","at":55}]}
            """
        case "/api/start":
            struct Start: Decodable { let team: String }
            let value = try JSONDecoder().decode(Start.self, from: request.httpBody ?? Data())
            starts.append(value.team)
            launched = true
            json = #"{"ok":true}"#
        case "/api/stop-work":
            struct Stop: Decodable { let team: String }
            let value = try JSONDecoder().decode(Stop.self, from: request.httpBody ?? Data())
            stopped.append(value.team)
            json = #"{"ok":true}"#
        default: return (404, Data())
        }
        return (200, Data(json.utf8))
    }
}
