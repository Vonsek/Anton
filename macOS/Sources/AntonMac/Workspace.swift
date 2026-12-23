import Combine
import Foundation
import JarvisKit

struct Draft: Equatable {
    var text = ""
    var file: URL?
    var editing: ThreadLine?
    var reply: ThreadLine?

    var message: String {
        let body = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if let editing { return MessageContent(editing).replacingCaption(body) }
        guard let reply else { return body }
        let quote = MessageContent(reply).visibleText
            .split(whereSeparator: \.isNewline).joined(separator: " ").prefix(230)
        return "> \(quote)\n\n" + body
    }

    var hasContent: Bool {
        if !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || file != nil { return true }
        guard let editing else { return false }
        return !MessageContent(editing).filenames.isEmpty
    }
}

@MainActor
final class Workspace: ObservableObject {
    @Published private(set) var state = AppState()
    @Published private(set) var service: Service?
    @Published private(set) var working = false
    private struct DraftRevision {
        let id = UUID()
        let contents: Draft
    }
    @Published private var drafts: [ChatID: DraftRevision] = [:] { didSet { keepDrafts() } }
    @Published var alert: String?
    private let vault: LinkVault
    private let transport: HostTransport
    private var generation = UUID()
    private var poll: UUID?
    private var navigation = UUID()
    private var beforeEdit: [ChatID: Draft] = [:]
    private var requested: [ChatID: String] = [:]
    private struct Delivery {
        let id: UUID
        let draft: Draft
        let files: [String]?
        let file: UploadSource.Identity?
        let uploadID: UUID?

        var operation: DeliveryRecovery.Operation { uploadID.map(DeliveryRecovery.Operation.attachment) ?? .message }
        /// A file that the host did not confirm by ID cannot be recognized after a restart.
        var signed: String? { files == nil || uploadID != nil ? draft.message : nil }
    }
    private var unconfirmed: [ChatID: Delivery] = [:]

    init(vault: LinkVault, transport: HostTransport) {
        self.vault = vault
        self.transport = transport
    }

    var paired: Bool { service != nil }
    var online: Bool { state.connection == .online }
    /// Why the computer turns this device away right now. The link and the drafts
    /// stay, because the owner may only have paused access there.
    var refusal: String? {
        guard case .refused(let reason) = state.connection else { return nil }
        return reason
    }
    var host: String { service?.api.pairing.baseURL.host ?? "" }
    var chat: ChatID { state.openChat ?? .jarvis }
    fileprivate struct EarlierPage {
        let until: String
        let newer: [String]
        let rows: [ThreadLine]
    }
    @Published private var previous: EarlierPage?
    @Published private var paging: UUID?
    var pageID: String? { previous?.until }
    var readingHistory: Bool { previous != nil }
    var hasNewer: Bool { previous?.newer.isEmpty == false }
    var loadingHistory: Bool { paging != nil }
    var hasEarlier: Bool {
        guard lines.first?.messageID != nil else { return false }
        let limit = chat == .jarvis && !readingHistory ? 40 : 60
        return lines.filter { !$0.isPending }.count >= limit
    }
    var lines: [ThreadLine] { previous?.rows ?? state.lines(for: chat) }
    var title: String { Present.title(for: chat, state: state.snapshot, detail: state.detail) }
    /// A thread is a conversation with Anton, not with a project lead.
    var inThread: Bool { chat.teamID.flatMap { state.snapshot?.team($0) }?.isThread == true }
    /// Changes when a different computer is paired, so late results can be dropped.
    var connectionID: UUID { generation }
    var draft: Draft {
        get { drafts[chat]?.contents ?? Draft() }
        set {
            let old = draft
            guard paired, old != newValue else { return }
            // The same words written again are a new message, not a retry. The host would drop them.
            // An untouched draft keeps its ID, and so does one whose file is chosen again after a restart.
            let changed = old.text != newValue.text || old.file != nil && old.file != newValue.file
            if changed, old.editing == nil, newValue.editing == nil { forgetDelivery(in: chat) }
            drafts[chat] = DraftRevision(contents: newValue)
        }
    }

    private func forgetDelivery(in chat: ChatID) {
        unconfirmed[chat] = nil
        guard let service, let saved = vault.recoveryData,
              let record = try? DeliveryRecovery(saved: saved, pairing: service.api.pairing, chat: chat,
                                                 text: nil, inMemoryID: nil) else { return }
        vault.saveRecovery(record.withoutMessage)
    }

    /// Keep unsent text through an app update. Files, quotes and edits belong
    /// to this run, so an edit keeps the text that it set aside.
    private func keepDrafts() {
        var texts = [String: String]()
        for (chat, revision) in drafts {
            let kept = revision.contents.editing == nil ? revision.contents : beforeEdit[chat]
            if let text = kept?.text, !text.isEmpty { texts[chat.teamID ?? ""] = text }
        }
        vault.saveDrafts(texts)
    }

    // A native picker may finish after a disconnect or a chat switch.
    // Bind both its file and its errors to the draft that opened it.
    struct AttachmentDestination: Equatable {
        fileprivate let host: UUID
        fileprivate let navigation: UUID
        fileprivate let chat: ChatID
        fileprivate let revision: UUID?
    }

    var attachmentDestination: AttachmentDestination? {
        guard paired, !working, draft.editing == nil else { return nil }
        return AttachmentDestination(host: generation, navigation: navigation, chat: chat, revision: drafts[chat]?.id)
    }

    func finishAttachment(_ result: Result<URL, Error>, for destination: AttachmentDestination) {
        guard attachmentDestination == destination else { return }
        switch result {
        case .success(let file): draft.file = file
        case .failure: alert = "Could not read the file. Choose a file smaller than 50 MB."
        }
    }

    var canType: Bool { !working || draft.editing == nil }
    var canSend: Bool {
        online && !working && draft.hasContent && !state.isLoading(chat)
            && (chat == .jarvis || inThread || state.detail?.launched == true)
    }

    // A member can fail more than once. Bind a button to this specific
    // occurrence and pairing, without carrying internal details into chat.
    struct Interruption: Hashable {
        fileprivate let host: UUID
        fileprivate let team: String
        fileprivate let member: String
        fileprivate let at: Int64

        fileprivate init?(_ need: Need, host: UUID) {
            guard need.kind == .fix, !need.team.isEmpty, need.at > 0,
                  !need.member.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            self.host = host
            team = need.team
            member = need.member
            at = need.at
        }
    }

    private var resumed = Set<Interruption>()

    private func pendingIssue(_ need: Need) -> Interruption? {
        guard let issue = Interruption(need, host: generation), !resumed.contains(issue) else { return nil }
        return issue
    }

    struct Approval: Equatable {
        fileprivate let host: UUID
        fileprivate let chat: ChatID
        let permission: Permission
        var id: String { permission.id }
    }

    private var answered = Set<String>()

    private func validPermission(_ request: Permission?, for team: String) -> Bool {
        guard let request, !team.isEmpty, request.team == team else { return false }
        return !request.id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !request.tool.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var chatsNeedingAttention: Set<ChatID> {
        let home = state.teamID(for: .jarvis)
        return Set(state.urgentNeeds.compactMap { need -> ChatID? in
            let decision = need.kind == .approve && validPermission(need.permission, for: need.team)
            guard decision || pendingIssue(need) != nil else { return nil }
            return need.team == home ? .jarvis : .team(need.team)
        })
    }

    var approval: Approval? {
        guard let team = state.teamID(for: chat) else { return nil }
        let request = state.permissions(for: chat).first { validPermission($0, for: team) }
            ?? state.urgentNeeds.first {
                $0.kind == .approve && $0.team == team && validPermission($0.permission, for: team)
            }?.permission
        guard let request else { return nil }
        return Approval(host: generation, chat: chat, permission: request)
    }

    func decide(_ request: Approval, allow: Bool) async {
        guard approval == request else { return }
        await answer(request, allow: allow)
    }

    private func answer(_ request: Approval, allow: Bool) async {
        await runControl({ $0.decide(permission: request.id, allow: allow) }) { _ in
            answered.insert(request.id)
            _ = reduce(.decided(permissionID: request.id))
        }
    }

    // A list of conversations shows what is waiting in all of them. The need
    // carries its own project, so the open chat is not part of the check.
    func listedApproval(for need: Need) -> Approval? {
        guard need.kind == .approve, let request = need.permission, validPermission(request, for: need.team) else { return nil }
        let home = state.teamID(for: .jarvis)
        return Approval(host: generation, chat: need.team == home ? .jarvis : .team(need.team), permission: request)
    }

    func decideListed(_ request: Approval, allow: Bool) async {
        // A list only shows the heading, so a longer request is allowed in its chat.
        guard !allow || !request.permission.needsOpening else { return }
        guard state.urgentNeeds.contains(where: { listedApproval(for: $0) == request }) else { return }
        await answer(request, allow: allow)
    }

    /// A notification never shows the request, so it can only refuse it.
    /// Returns false while the request still waits for an answer.
    func denyFromNotification(_ id: String) async -> Bool {
        if paired { await refresh() } else { await restore() }
        guard paired, state.failures == 0, state.snapshot != nil else { return false }
        if let request = state.urgentNeeds.lazy.compactMap({ self.listedApproval(for: $0) }).first(where: { $0.id == id }) {
            await decideListed(request, allow: false)
        }
        return !state.urgentNeeds.contains { $0.permission?.id == id }
    }

    func listedInterruption(for need: Need) -> Interruption? { pendingIssue(need) }

    func retryListed(_ issue: Interruption) async {
        guard state.urgentNeeds.contains(where: { pendingIssue($0) == issue }) else { return }
        await resume(issue)
    }

    var directInterruption: Interruption? {
        guard chat == .jarvis || inThread, approval == nil, let home = state.teamID(for: chat) else { return nil }
        for need in state.urgentNeeds where need.team == home {
            if let issue = pendingIssue(need) { return issue }
        }
        return nil
    }

    func retry(_ issue: Interruption) async {
        guard directInterruption == issue else { return }
        await resume(issue)
    }

    private func resume(_ issue: Interruption) async {
        await runControl({ $0.retry(member: issue.member, at: issue.at) }) { _ in
            resumed.insert(issue)
        }
    }

    var supportsThreads: Bool { state.snapshot?.supportsThreads == true }

    private var threadRequest: (project: String?, id: UUID)?

    /// Opens the thread the host created. Nothing opens if the answer is lost,
    /// and asking again then returns that thread instead of a second one.
    func newThread(in project: HostProject? = nil) async {
        guard supportsThreads else { return }
        let folder = project?.path
        let request = threadRequest.flatMap { $0.project == folder ? $0.id : nil } ?? UUID()
        threadRequest = (folder, request)
        let identity = generation
        var created = ""
        await runControl({ $0.newThread(project: folder, requestID: request) }) { created = $0.message }
        guard identity == generation, !created.isEmpty, !Task.isCancelled else { return }
        await open(.team(created))
    }

    /// Archiving removes this device's draft and stops the thread, and only Windows can bring it back.
    func archivingLosesSomething(_ id: String) -> Bool {
        let chat = ChatID.team(id), team = state.snapshot?.team(id)
        return drafts[chat]?.contents.hasContent == true || beforeEdit[chat]?.hasContent == true
            || team?.isThinking == true || team?.live != nil || team?.working ?? 0 > 0
    }

    /// Windows keeps the history. Only this device's draft is removed.
    func archiveThread(_ id: String) async {
        guard state.snapshot?.team(id)?.isThread == true else { return }
        let target = ChatID.team(id)
        await runControl({ $0.archiveThread(id) }) { _ in
            drafts[target] = nil
            beforeEdit[target] = nil
            unconfirmed[target] = nil
            requested[target] = nil
            guard chat == target else { return }
            closeSearch()
            leaveTrail()
            _ = reduce(.openChat(.jarvis))
        }
    }

    /// An archived thread cannot be opened here. What was said for it waits in the main
    /// chat, where the owner can send it or remove it.
    func place(for chat: ChatID) -> ChatID {
        guard let id = chat.teamID, state.snapshot?.archived?.contains(id) == true else { return chat }
        return .jarvis
    }

    /// Spoken text uses the composer's delivery path, so a lost answer can be
    /// retried without a duplicate. An unfinished draft is never sent unseen.
    func dictate(_ text: String, into spokenTo: ChatID) async {
        guard paired else { return }
        let target = place(for: spokenTo)
        let existing = drafts[target]?.contents ?? Draft()
        var next = existing
        next.text = [existing.text, text].filter { !$0.isEmpty }.joined(separator: " ")
        drafts[target] = DraftRevision(contents: next)
        guard existing == Draft(), chat == target, target == spokenTo, canSend else { return }
        await send()
    }

    struct ResourceControls: Equatable {
        fileprivate let host: UUID
        let settings: HostResources
    }

    enum ResourceChange {
        case mode(HostResources.Mode)
        case ownerPause(Bool)

        fileprivate func matches(_ settings: HostResources) -> Bool {
            switch self {
            case .mode(let mode): return settings.mode == mode
            case .ownerPause(let paused): return settings.pausedHeavy == paused
            }
        }

        fileprivate func request(_ api: API) -> URLRequest {
            switch self {
            case .mode(let mode): return api.setResourceMode(mode)
            case .ownerPause(let paused): return api.setHeavyWorkPaused(paused)
            }
        }
    }

    private struct ResourceReceipt {
        let original: ResourceControls
        let change: ResourceChange
        let after: Int64
    }

    @Published private var pendingResource: ResourceReceipt?
    @Published private(set) var resourceIssue: String?

    var resourceControls: ResourceControls? {
        if let pendingResource { return pendingResource.original }
        guard let snapshot = state.snapshot, snapshot.now > 0, let settings = snapshot.resources else { return nil }
        return ResourceControls(host: generation, settings: settings)
    }

    var awaitingResources: Bool { pendingResource != nil }
    var canChangeResources: Bool {
        online && state.failures == 0 && !working && !awaitingResources && resourceControls != nil
    }

    func changeResources(_ change: ResourceChange, from displayed: ResourceControls) async {
        guard canChangeResources, displayed == resourceControls, !change.matches(displayed.settings),
              state.snapshot != nil else { return }
        let timestamp = hostClock
        resourceIssue = nil
        await runControl(change.request) { _ in
            pendingResource = ResourceReceipt(original: displayed, change: change, after: timestamp)
        }
        guard displayed.host == generation else { return }
        if let alert { resourceIssue = alert }
    }

    // An accepted POST can arrive before Windows publishes the new state.
    // Keep the last confirmed settings until a newer dashboard reports it.
    private func confirmResources(_ snapshot: JarvisState) {
        guard let receipt = pendingResource, snapshot.now > receipt.after else { return }
        pendingResource = nil
        guard let settings = snapshot.resources, receipt.change.matches(settings) else {
            resourceIssue = "The server returned an unexpected response."
            return
        }
        resourceIssue = nil
    }

    private func reduce(_ action: AppAction) -> [Effect] {
        var next = state
        let effects = AppReducer.reduce(&next, action, automaticReads: false)
        if case .stateLoaded(let snapshot, _) = action { hostClock = snapshot.now }
        if state != next, !onlyTimePassed(to: next) { state = next }
        return effects
    }

    private var hostClock: Int64 = 0

    /// Every answer carries the computer's clock. Publishing it alone would draw
    /// every view again at each look, so an idle screen follows it more slowly.
    private func onlyTimePassed(to next: AppState) -> Bool {
        guard let old = state.snapshot, let new = next.snapshot, new.now >= old.now, new.now - old.now < 30_000 else { return false }
        var same = next
        same.snapshot?.now = old.now
        guard same == state else { return false }
        // The first minute of a turn is counted in seconds, and an unread reply
        // asks for its receipt again at the next look.
        return !new.teams.contains { team in
            team.unread > 0 || team.live?.startedAt.map { new.now - $0 < 60_000 } == true
        }
    }

    private var now: Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    func restore() async {
        guard !paired, !working else { return }
        do {
            guard let saved = try vault.read() else { return }
            restoreDrafts()
            service = Service(api: API(pairing: saved), transport: transport)
            await open(.jarvis)
        } catch { alert = "Unable to open the Keychain." }
    }

    private func restoreDrafts() {
        var kept = [ChatID: DraftRevision]()
        for (team, text) in vault.draftTexts {
            kept[team.isEmpty ? .jarvis : .team(team)] = DraftRevision(contents: Draft(text: text))
        }
        drafts = kept
    }

    /// The saved record is signed with the key. Sign it again with the new one, so that a
    /// message that may already have arrived is not sent twice after a restart.
    private func record(for link: Pairing) -> Data? {
        guard let old = service?.api.pairing, old.baseURL == link.baseURL else { return nil }
        let saved = vault.recoveryData
        var record: Data?
        for chat in Set(unconfirmed.keys).union(drafts.keys) {
            let delivery = unconfirmed[chat], text = delivery.map(\.signed) ?? drafts[chat]?.contents.message
            // After a restart only the old record knows the ID.
            let known = try? DeliveryRecovery(saved: saved, pairing: old, chat: chat, text: text, inMemoryID: nil)
            guard let id = delivery?.id ?? known.flatMap({ $0.retry ? $0.id : nil }) else { continue }
            let renewed = try? DeliveryRecovery(saved: record, pairing: link, chat: chat, text: text,
                                                inMemoryID: id, operation: delivery?.operation ?? .message)
            record = renewed?.pending ?? record
        }
        return record
    }

    func pair(_ text: String) async {
        guard !paired || refusal != nil, !working else { return }
        guard case .success(let link) = Pairing.desktopLink(address: text) else {
            alert = "This link is invalid. Copy a new link from Windows."
            return
        }
        let candidate = Service(api: API(pairing: link), transport: transport)
        let identity = generation
        working = true
        alert = nil
        defer { if identity == generation { working = false } }
        do {
            let snapshot = try await candidate.snapshot()
            guard identity == generation, !Task.isCancelled else { return }
            // The Keychain could not be read, but the drafts of this computer are still there.
            let unread = !paired && vault.savedAddress == link.baseURL
            do { try vault.save(link) }
            catch {
                alert = "Unable to open the Keychain."
                return
            }
            vault.saveRecovery(record(for: link))
            if service?.api.pairing.baseURL == link.baseURL {
                // A new key for the same computer. Keep the drafts and the open chat.
                generation = UUID()
                poll = nil
                requested = [:]
                service = candidate
            } else {
                if paired { forget() }
                if unread { restoreDrafts() }
                service = candidate
                _ = reduce(.openChat(.jarvis))
            }
            working = false
            _ = reduce(.stateLoaded(snapshot, at: now))
        } catch {
            guard identity == generation else { return }
            fail(error, fallback: "The connection was refused. Check your settings on Windows.")
        }
    }

    /// Only the owner's own button ends the pairing. A refusal never does.
    func disconnect() {
        forget()
        vault.saveRecovery(nil)
        do { try vault.clear() }
        catch { alert = "Unable to open the Keychain." }
    }

    private func forget() {
        closeSearch()
        leaveTrail()
        generation = UUID()
        poll = nil
        service = nil
        drafts = [:]
        beforeEdit = [:]
        requested = [:]
        unconfirmed = [:]
        threadRequest = nil
        homeActivity = nil
        resumed = []
        answered = []
        pendingResource = nil
        resourceIssue = nil
        working = false
        alert = nil
        hostClock = 0
        _ = reduce(.unpaired)
    }

    private func fail(_ error: Error, fallback: String) {
        let problem = error as? JarvisError
        switch problem {
        case .unauthorized?, .switchedOff?:
            if paired, let problem { _ = reduce(.stateFailed(problem)) }
            alert = problem?.message
        case .decoding?: alert = "The server returned an unexpected response."
        case .busy?: alert = JarvisError.busy.message
        case .server(let reason)?, .refused(let reason)?: alert = reason
        default: alert = fallback
        }
    }

    func open(_ choice: ChatID) async {
        guard service != nil else { return }
        trail = []
        await show(choice)
    }

    private func show(_ choice: ChatID, at origin: Origin? = nil) async {
        // Any opened thread or project ends the wait for a lost answer.
        if choice != .jarvis { threadRequest = nil }
        closeSearch()
        showLatest()
        previous = origin?.page
        landing = origin?.line
        navigation = UUID()
        poll = nil
        _ = reduce(.openChat(choice))
        await refresh()
    }

    /// Where a link was pressed: the chat, the page and the message, if the
    /// reader was not at the end.
    struct Origin {
        let chat: ChatID
        fileprivate let page: EarlierPage?
        fileprivate let line: String?
    }

    /// The chats that links led through, newest last. Any other way to a chat ends it.
    @Published private(set) var trail = [Origin]()
    private var landing: String?

    /// The message to scroll to after a step back, while it is still shown.
    var returnLine: String? {
        guard let landing, lines.contains(where: { $0.id == landing }) else { return nil }
        return landing
    }

    /// Also ends a link that is still being opened.
    func leaveTrail() {
        trail = []
        showLatest()
        navigation = UUID()
    }

    func leadsBack(_ steps: Int, to target: ChatID) -> Bool {
        steps > 0 && trail.count >= steps && trail[trail.count - steps].chat == target
    }

    func goBack(_ steps: Int = 1) async {
        guard service != nil, steps > 0, trail.count >= steps else { return }
        let origin = trail[trail.count - steps]
        trail.removeLast(steps)
        await show(origin.chat, at: origin)
    }

    private func destination(_ link: ChatLink) -> ChatID? {
        if link.team == state.snapshot?.jarvisTeam { return .jarvis }
        return state.snapshot?.team(link.team).map { ChatID.team($0.id) }
    }

    /// Opens the chat that a link in an answer names. `line` is the message to
    /// return to, or nil when the reader is at the end.
    func follow(_ link: ChatLink, from line: String?) async {
        guard let service else { return }
        let place = navigation, identity = generation
        func unmoved() -> Bool { navigation == place && generation == identity && !Task.isCancelled }
        if destination(link) == nil {
            // A thread that was just started may not have reached this device yet.
            while working && unmoved() { try? await Task.sleep(for: .milliseconds(100)) }
            guard unmoved() else { return }
            poll = nil
            await refresh()
            guard unmoved() else { return }
        }
        guard let target = destination(link) else {
            alert = unreachable(link)
            return
        }
        let origin = Origin(chat: chat, page: previous, line: line)
        var page: MessagePage?
        if let message = link.message, let team = state.teamID(for: target) {
            // Without the message, the link still leads to its chat.
            page = try? await messagePage(target, team: team, until: message, using: service, while: unmoved)
            guard unmoved() else { return }
        }
        if target != chat { trail.append(origin) }
        if let page { present(page) } else { await show(target) }
    }

    private func unreachable(_ link: ChatLink) -> String {
        if state.failures > 0 { return refusal ?? "Offline" }
        guard let archived = state.snapshot?.archived else { return "Unavailable" }
        if archived.contains(link.team) { return "The thread is archived" }
        return link.isThread ? "The conversation no longer exists" : "The project is no longer available."
    }

    private struct MessagePage {
        let chat: ChatID
        let until: String
        let detail: TeamDetail?
        let rows: [ThreadLine]
    }

    /// A chat up to one message, checked before the screen changes. Returns nil
    /// when the owner has moved on.
    private func messagePage(_ target: ChatID, team hostTeam: String, until message: String, using service: Service,
                             while current: @MainActor () -> Bool) async throws -> MessagePage? {
        var detail: TeamDetail?
        if let id = target.teamID {
            let loaded = try await service.decode(TeamDetail.self, service.api.team(id))
            guard current() else { return nil }
            guard loaded.id == id else { throw JarvisError.decoding }
            detail = loaded
        }
        let page = try await service.decode(HistoryPage.self, service.api.history(team: hostTeam, until: message))
        guard current(), state.teamID(for: target) == hostTeam else { return nil }
        let lead = detail?.members.first(where: { $0.isLead && !$0.name.isEmpty })?.name ?? "lead"
        let rows = try page.rows(for: target, hostTeam: hostTeam, until: message, lead: lead,
                                 direct: state.snapshot?.team(hostTeam)?.isThread == true)
        return MessagePage(chat: target, until: message, detail: detail, rows: rows)
    }

    private func present(_ page: MessagePage) {
        showLatest()
        poll = nil
        navigation = UUID()
        previous = EarlierPage(until: page.until, newer: [], rows: page.rows)
        _ = reduce(.openChat(page.chat))
        if let detail = page.detail { _ = reduce(.detailLoaded(detail, at: now)) }
        closeSearch()
    }

    @Published private(set) var searchHits = [ConversationMatch]()
    @Published private(set) var searching = false
    @Published private(set) var searchIssue: String?
    private var searchRequest: UUID?

    func closeSearch() {
        searchRequest = nil
        searchHits = []
        searching = false
        searchIssue = nil
    }

    func searchConversations(_ query: String) async {
        guard !Task.isCancelled else { return }
        closeSearch()
        let phrase = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !phrase.isEmpty else { return }
        guard let service, online else { searchIssue = "Offline"; return }
        let request = UUID()
        searchRequest = request
        searching = true
        defer { if searchRequest == request { searching = false } }
        do {
            try await Task.sleep(for: .milliseconds(220))
            guard searchRequest == request else { return }
            let result = try await service.decode(SearchPage.self, service.api.search(phrase))
            guard searchRequest == request, !Task.isCancelled, let snapshot = state.snapshot else { return }
            searchHits = result.matches(in: snapshot)
        } catch {
            guard searchRequest == request, !Task.isCancelled else { return }
            searchFailed(error)
        }
    }

    private func searchFailed(_ error: Error) {
        switch error as? JarvisError {
        case .unauthorized?, .switchedOff?:
            fail(error, fallback: "The connection was refused. Check your settings on Windows.")
            searchIssue = alert
        case .decoding?: searchIssue = "The server returned an unexpected response."
        default: searchIssue = "The Windows PC could not perform this action."
        }
    }

    func openSearchHit(_ hit: ConversationMatch) async -> Bool {
        guard let service, let request = searchRequest, !searching, !working, online,
              searchHits.contains(hit), hit.hostTeam == state.teamID(for: hit.chat) else { return false }
        searching = true
        searchIssue = nil
        defer { if searchRequest == request { searching = false } }
        do {
            if let id = hit.chat.teamID {
                guard let project = state.snapshot?.team(id), !project.isJarvis, id != state.snapshot?.jarvisTeam else {
                    searchIssue = "The project is no longer available."
                    return false
                }
            }
            guard let page = try await messagePage(hit.chat, team: hit.hostTeam, until: hit.boundary, using: service,
                                                   while: { searchRequest == request && !Task.isCancelled }),
                  !working else { return false }

            // Open only after validating the exact hit. Showing the live chat
            // first could acknowledge unread replies newer than this result.
            trail = []
            present(page)
            return true
        } catch {
            guard searchRequest == request, !Task.isCancelled else { return false }
            searchFailed(error)
            return false
        }
    }

    func showLatest() {
        paging = nil
        previous = nil
        landing = nil
    }

    func earlier() async {
        guard let boundary = lines.first?.messageID else { return }
        var back = previous?.newer ?? []
        if let previous { back.append(previous.until) }
        await page(until: boundary, newer: back)
    }

    func newer() async {
        guard var back = previous?.newer, let boundary = back.popLast() else { return }
        await page(until: boundary, newer: back)
    }

    private func page(until boundary: String, newer: [String]) async {
        guard let service, online, !working, paging == nil,
              let team = state.teamID(for: chat), !boundary.isEmpty else { return }
        let request = UUID(), target = chat
        paging = request
        alert = nil
        defer { if paging == request { paging = nil } }
        do {
            let result = try await service.decode(HistoryPage.self, service.api.history(team: team, until: boundary))
            guard paging == request, !Task.isCancelled, target == chat, team == state.teamID(for: chat) else { return }
            let lead = state.detail?.members.first(where: { $0.isLead && !$0.name.isEmpty })?.name ?? "lead"
            let messages = try result.rows(for: target, hostTeam: team, until: boundary, lead: lead, direct: inThread)
            landing = nil
            previous = EarlierPage(until: boundary, newer: newer, rows: messages)
        } catch {
            guard paging == request, !Task.isCancelled else { return }
            fail(error, fallback: "The Windows PC could not perform this action.")
        }
    }

    // A snapshot can arrive while a different window is active or the reader
    // is looking at history. Only the rendered row can request a receipt.
    var latestReplyID: String? {
        guard !readingHistory, let snapshot = state.snapshot, snapshot.supportsReadThrough else { return nil }
        let messages: [ChatLine]
        switch chat {
        case .jarvis: messages = snapshot.jarvis
        case .team(let team):
            guard let detail = state.detail, detail.id == team else { return nil }
            messages = detail.messages
        }
        return messages.last(where: { !$0.isFromOwner && $0.to == "user" })?.id
    }

    func readVisible(_ message: String, in target: ChatID) async {
        guard let service, online, chat == target, !Task.isCancelled,
              let team = state.teamID(for: target), latestReplyID == message,
              state.snapshot?.team(team)?.unread ?? 0 > 0,
              requested[target] != message else { return }
        let identity = generation
        requested[target] = message
        do {
            try await service.action(service.api.read(team: team, through: message))
        } catch {
            guard generation == identity, requested[target] == message else { return }
            // Asking again cannot change a refusal. The next poll shows if the link is off.
            if case .refused? = error as? JarvisError { return }
            requested[target] = nil
            guard !Task.isCancelled, chat == target else { return }
            fail(error, fallback: "The Windows PC could not perform this action.")
        }
    }

    func refresh() async {
        guard !working else { return }
        await loadLatest()
    }

    private func loadLatest() async {
        guard let service, poll == nil else { return }
        let request = UUID()
        poll = request
        defer { if poll == request { poll = nil } }
        do {
            let snapshot = try await service.snapshot()
            guard poll == request, !Task.isCancelled else { return }
            // The project and its dashboard are one poll. A reachable dashboard
            // must not erase the failure counter of an unavailable project.
            var project: TeamDetail?
            if let id = chat.teamID {
                guard snapshot.team(id) != nil else {
                    alert = inThread ? "The thread is archived" : "The project is no longer available."
                    await open(.jarvis)
                    return
                }
                let detail = try await service.decode(TeamDetail.self, service.api.team(id))
                guard poll == request, !Task.isCancelled else { return }
                guard detail.id == id else { throw JarvisError.decoding }
                project = detail
            }
            _ = reduce(.stateLoaded(snapshot, at: now))
            confirmResources(snapshot)
            if !resumed.isEmpty {
                // A successful retry can precede the next Windows status update.
                resumed.formIntersection(snapshot.needs.compactMap { Interruption($0, host: generation) })
            }
            if let project { _ = reduce(.detailLoaded(project, at: now)) }
            if !answered.isEmpty {
                // Both endpoints can briefly repeat an acknowledged request.
                // Keep its ID only while one of them still lists it.
                let listed = snapshot.needs.compactMap { $0.permission?.id } + (project?.perms.map(\.id) ?? [])
                answered.formIntersection(listed)
                for id in answered { _ = reduce(.decided(permissionID: id)) }
            }
        } catch {
            guard poll == request, !Task.isCancelled else { return }
            let problem = JarvisError.wrap(error)
            _ = reduce(.stateFailed(problem))
            switch problem {
            case .decoding:
                fail(problem, fallback: "The server returned an unexpected response.")
            default: break // AppReducer keeps a visible offline or refused state while polls back off.
            }
        }
    }

    func edit(_ line: ThreadLine) {
        guard line.isMine, !line.isPending, line.messageID != nil, !working else { return }
        if draft.editing == nil { beforeEdit[chat] = draft }
        draft = Draft(text: MessageContent(line).caption, editing: line)
    }

    func cancelEdit() {
        draft = beforeEdit.removeValue(forKey: chat) ?? Draft()
    }

    private func prepareDelivery(_ contents: Draft, to target: ChatID, using service: Service, identity: UUID)
        async throws -> (Delivery, DeliveryRecovery) {
        let source: UploadSource?
        if let file = contents.file {
            source = try await service.readUpload(file)
            guard identity == generation else { throw CancellationError() }
        } else {
            source = nil
        }
        let previous = unconfirmed[target].flatMap {
            $0.draft == contents && $0.file == source?.identity ? $0 : nil
        }

        func plan(_ operation: DeliveryRecovery.Operation, text: String?, previousID: UUID? = nil) throws -> DeliveryRecovery {
            try DeliveryRecovery(saved: vault.recoveryData, pairing: service.api.pairing, chat: target,
                                 text: text, inMemoryID: previousID, operation: operation)
        }
        var paths = previous?.files
        var uploadID = previous?.uploadID
        if let source, previous == nil {
            let upload = try plan(.upload(source.identity), text: nil)
            vault.saveRecovery(upload.pending)
            try Task.checkCancellation()
            let receipt = try await service.upload(source, to: target, id: upload.id)
            guard identity == generation else { throw CancellationError() }
            if receipt.keyed {
                uploadID = upload.id
            } else if upload.retry {
                // A host downgrade cannot turn a lost keyed response into a
                // new delivery. Keep the original marker for a later retry.
                let original = try plan(.attachment(upload.id), text: contents.message)
                guard !original.retry else { throw JarvisError.decoding }
            }
            paths = [receipt.path]
        }

        func delivery(_ id: UUID) -> Delivery {
            Delivery(id: id, draft: contents, files: paths, file: source?.identity, uploadID: uploadID)
        }
        let draft = delivery(UUID())
        let recovery = try plan(draft.operation, text: draft.signed, previousID: previous?.id)
        return (delivery(recovery.id), recovery)
    }

    func send() async {
        guard canSend, let service, let submitted = drafts[chat] else { return }
        let target = chat, contents = submitted.contents, identity = generation
        let pending = UUID().uuidString
        working = true
        poll = nil
        alert = nil
        do {
            if let old = contents.editing, let id = old.messageID {
                try await service.action(service.api.edit(target, id: id, expected: old.text, text: contents.message))
            } else {
                let delivery: Delivery
                let recovery: DeliveryRecovery
                do {
                    (delivery, recovery) = try await prepareDelivery(contents, to: target, using: service, identity: identity)
                } catch let error as DecodingError {
                    // A corrupt cache cannot prove whether this is a replay.
                    // Keep the draft and require another explicit send.
                    guard identity == generation else { return }
                    vault.saveRecovery(nil)
                    throw error
                }
                guard identity == generation else { return }
                try Task.checkCancellation()
                unconfirmed[target] = delivery
                vault.saveRecovery(recovery.pending)
                // A failed reply can follow an accepted delivery. A manual retry
                // may already be visible in Windows history, so never predict a
                // second bubble or upload the same file a second time.
                if !recovery.retry {
                    // Windows trims the text before adding the first attachment line.
                    // A quote without a typed body still has a trailing paragraph break.
                    var expected = contents.message.trimmingCharacters(in: .whitespacesAndNewlines)
                    for path in delivery.files ?? [] {
                        if !expected.isEmpty { expected += "\n" }
                        expected += "Bifogad fil: \(path)"
                    }
                    _ = reduce(.sendStarted(target, text: expected, localID: pending, at: now, awaitingReceipt: true))
                }
                let reply = try await service.action(service.api.say(
                    contents.message, to: target, files: delivery.files, deliveryID: delivery.id
                ))
                guard identity == generation else { return }
                vault.saveRecovery(recovery.confirmed)
                if !recovery.retry {
                    _ = reduce(.sendAcknowledged(target, localID: pending, messageID: reply.messageID, at: now))
                }
                unconfirmed[target] = nil
            }
            guard identity == generation else { return }
            if chat == target { showLatest() }
            // The owner can clear and retype identical words while Windows replies.
            if drafts[target]?.id == submitted.id {
                drafts[target] = beforeEdit.removeValue(forKey: target).map { DraftRevision(contents: $0) }
            }
        } catch {
            guard identity == generation else { return }
            _ = reduce(.sendFailed(target, localID: pending))
            if error is FileProblem || error is CocoaError {
                alert = "Could not read the file. Choose a file smaller than 50 MB."
            } else {
                fail(error, fallback: contents.editing == nil
                     ? "Could not send this message. Check the conversation before trying again."
                     : "The message has changed. Check the latest version before saving.")
            }
        }
        if identity == generation {
            working = false
            await refresh()
        }
    }

    var activity: LiveActivity? { state.teamID(for: chat).flatMap { state.current?.team($0) }?.live }

    // The dashboard leaves out the steps. A project's own poll has them, and the
    // main chat asks for them only while its list is open.
    @Published private var homeActivity: LiveActivity?
    var steps: [LiveStep] {
        guard let activity else { return [] }
        if !activity.recent.isEmpty || chat != .jarvis { return activity.recent }
        return homeActivity?.startedAt == activity.startedAt ? homeActivity?.recent ?? [] : []
    }

    func loadSteps() async {
        guard chat == .jarvis, let service, online, let home = state.teamID(for: .jarvis), activity != nil else { return }
        let identity = generation
        guard let team = try? await service.decode(TeamDetail.self, service.api.team(home)),
              identity == generation, team.id == home, !Task.isCancelled else { return }
        homeActivity = team.live
    }

    /// The host stops everyone in the team, also those that wait for approval, and keeps
    /// the team ready for the next message.
    func stopWork() async {
        guard let id = state.teamID(for: chat) else { return }
        await runControl { $0.stopWork(team: id) }
    }

    var stopTarget: StopTarget { StopTarget(connection: generation, chat: chat, started: activity?.startedAt) }

    func stopWork(_ shown: StopTarget) async {
        guard shown == stopTarget else { return }
        await stopWork()
    }

    // Until Windows sends the next snapshot, stale buttons can still be
    // visible. Do not let a second tap approve or start the same work.
    private func finishControl(_ identity: UUID) async {
        guard identity == generation else { return }
        // Opening another chat invalidates the poll while working blocks its
        // replacement. Repeat the read only, including a switch away and back.
        var selection: UUID
        repeat {
            selection = navigation
            await loadLatest()
            guard identity == generation else { return }
        } while selection != navigation && !Task.isCancelled
        working = false
    }

    func perform(_ operation: (API) -> URLRequest) async {
        await runControl(operation)
    }

    private func runControl(_ operation: (API) -> URLRequest, accepted: (ActionReply) -> Void = { _ in }) async {
        guard let service, !working, online else { return }
        let identity = generation
        poll = nil
        working = true
        alert = nil
        do {
            let reply = try await service.action(operation(service.api))
            guard identity == generation else { return }
            accepted(reply)
        } catch {
            guard identity == generation else { return }
            fail(error, fallback: "The Windows PC could not perform this action.")
        }
        await finishControl(identity)
    }
}

/// The turn that a visible Stop button belongs to. A click that arrives after
/// the chat or the turn has changed must not stop something else.
struct StopTarget: Equatable {
    fileprivate let connection: UUID
    fileprivate let chat: ChatID
    fileprivate let started: Int64?
}

private extension Service {
    struct HostState: Decodable {
        let snapshot: JarvisState
        enum Field: String, CodingKey { case teams, jarvis }
        init(from decoder: Decoder) throws {
            let frame = try decoder.container(keyedBy: Field.self)
            _ = try frame.nestedUnkeyedContainer(forKey: .teams)
            _ = try frame.nestedUnkeyedContainer(forKey: .jarvis)
            snapshot = try JarvisState(from: decoder)
        }
    }

    func snapshot() async throws -> JarvisState {
        try await decode(HostState.self, api.state()).snapshot
    }
}
