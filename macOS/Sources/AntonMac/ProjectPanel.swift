import SwiftUI
import JarvisKit

extension View {
    /// A different interruption can replace a button without moving it.
    func waitForRetryReview<Identity: Hashable>(_ identity: Identity) -> some View {
        modifier(RetryReview()).id(identity)
    }
}

private struct RetryReview: ViewModifier {
    @State private var seen = false

    func body(content: Content) -> some View {
        content.disabled(!seen).task {
            do { try await Task.sleep(for: .milliseconds(500)) }
            catch { return }
            if !Task.isCancelled { seen = true }
        }
    }
}

/// A choice can start work named only in its detail. Keep the whole option readable.
struct OwnerQuestionsView: View {
    @ObservedObject var model: Workspace
    @Environment(\.words) private var words
    @State private var seen: [Workspace.PresentedQuestion] = []

    var body: some View {
        let questions = model.currentQuestions
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                ForEach(questions, id: \.self) { shown in
                    VStack(alignment: .leading, spacing: 8) {
                        Text(verbatim: shown.ask.question).font(.headline)
                        ForEach(shown.ask.options, id: \.label) { option in
                            Button {
                                Task { await model.choose(option, for: shown) }
                            } label: {
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(verbatim: option.label).fontWeight(.medium)
                                    if shown.ask.recommended && option == shown.ask.options.first {
                                        Text(words("Recommended")).font(.caption)
                                    }
                                    if !option.detail.isEmpty {
                                        Text(verbatim: option.detail).font(.callout).foregroundStyle(.secondary)
                                    }
                                }
                                .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            }
                            .buttonStyle(.bordered)
                        }
                    }
                }
            }
            .padding(10)
        }
        .frame(maxHeight: 180)
        .background(.regularMaterial, in: .rect(cornerRadius: 12))
        .disabled(!model.canChoose || seen != questions)
        .id(questions)
        .task(id: questions) {
            // A second tap must not choose the answer that just moved into place.
            do { try await Task.sleep(for: .milliseconds(500)) }
            catch { return }
            if !Task.isCancelled { seen = questions }
        }
    }
}

/// Every request gets a card of its own, so a press that began on one never counts for the next.
struct PermissionView: View {
    let request: Workspace.Approval
    let model: Workspace

    var body: some View { PermissionCard(request: request, model: model).id(request.id) }
}

private struct PermissionCard: View {
    let request: Workspace.Approval
    @ObservedObject var model: Workspace
    @Environment(\.words) var words
    /// The next request takes the same place, so its buttons wait until it can have been seen.
    @State private var seen = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(words("Waiting for approval"), systemImage: "hand.raised").font(.headline)
            Text(verbatim: words.tool(request.permission.tool)).fontWeight(.medium)
            // The text font joins two hyphens into one dash, which would misstate a command.
            Text(verbatim: Permission.visible(request.permission.detail)).font(.callout.monospaced())
                .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            if let full = request.permission.full { RequestText(text: Permission.visible(full)) }
            HStack {
                Button(words("Allow")) { decide(true) }.buttonStyle(.borderedProminent)
                Button(words("Deny")) { decide(false) }
            }.disabled(!model.online || model.working || !seen)
        }.padding(16).frame(maxWidth: .infinity, alignment: .leading)
            .background(.regularMaterial, in: .rect(cornerRadius: 16))
            .task {
                try? await Task.sleep(for: .milliseconds(500))
                if !Task.isCancelled { seen = true }
            }
    }

    private func decide(_ allowed: Bool) {
        Task { await model.decide(request, allow: allowed) }
    }
}

/// Everything that would be allowed. A long request scrolls in its own box.
private struct RequestText: View {
    let text: String

    var body: some View {
        Group {
            if text.count > 300 || text.filter({ $0 == "\n" }).count > 7 {
                ScrollView { content }.frame(height: 180).scrollIndicatorsFlash(onAppear: true)
            } else {
                content
            }
        }
        .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 8))
        // Code keeps its order when the app's language is written from the right.
        .environment(\.layoutDirection, .leftToRight)
    }

    private var content: some View {
        Text(verbatim: text).font(.callout.monospaced()).textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .padding(10).frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Keep the same evidence colors when the window is inactive.
private struct RoadmapTrack: ProgressViewStyle {
    let tint: Color
    let track: Color
    let motion: Animation?

    func makeBody(configuration: Configuration) -> some View {
        let fraction = CGFloat(configuration.fractionCompleted ?? 0)
        return GeometryReader { proxy in
            ZStack(alignment: .leading) {
                Capsule().fill(track)
                Capsule()
                    .fill(LinearGradient(colors: [tint, tint.opacity(0.90)], startPoint: .leading, endPoint: .trailing))
                    .frame(width: proxy.size.width * fraction)
                    .animation(motion, value: fraction)
            }
        }
        .frame(height: 8)
    }
}

struct ProjectPanel: View {
    @ObservedObject var model: Workspace
    @Environment(\.words) var words
    @Environment(\.colorScheme) var scheme
    @Environment(\.accessibilityReduceMotion) var reduced
    private var palette: Palette { Palette(dark: scheme == .dark) }
    private var liveTint: Color {
        palette.dark ? Color(red: 0.60, green: 0.70, blue: 1) : Color(red: 0.18, green: 0.31, blue: 0.65)
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text(words("Goals")).font(.headline)
                if let info = model.state.detail {
                    if info.roadmapError {
                        Label(words("The server returned an unexpected response."), systemImage: "exclamationmark.triangle")
                    } else if let goal = info.roadmap {
                        if let progress = RoadmapProgress(goal) {
                            roadmap(goal, progress)
                        } else {
                            Label(words("The server returned an unexpected response."), systemImage: "exclamationmark.triangle")
                        }
                    } else {
                        Text(words("No milestones yet")).foregroundStyle(.secondary)
                    }
                    if let board = ProjectBoard(info) {
                        Divider()
                        localBoard(board, hasLinkedGoal: info.roadmap != nil)
                    }
                    Divider()
                    Text(words("Team")).font(.headline)
                    ForEach(info.members) { member in
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text(verbatim: member.name).fontWeight(.medium)
                                Spacer()
                                Text(words.status(member.status)).font(.caption).foregroundStyle(.secondary)
                            }
                            if !member.activity.isEmpty {
                                Text(verbatim: words.host(member.activity)).foregroundStyle(.secondary).font(.callout).lineLimit(4)
                            }
                            if member.status == "error", let failure = model.projectFailure(for: member.id) {
                                Button(words("Try again")) {
                                    Task { await model.retryProjectFailure(failure) }
                                }.disabled(!model.canRetry)
                                .waitForRetryReview(failure)
                            } else if member.status == "paused", let issue = model.projectPause(for: member.id) {
                                Button(words(issue.actionTitle)) {
                                    Task { await model.resumeProjectPause(issue) }
                                }.disabled(!model.canRetry)
                                .waitForRetryReview(issue)
                            }
                        }
                    }
                } else { ProgressView().controlSize(.small) }
            }
            .padding(20).frame(maxWidth: .infinity, alignment: .leading)
        }.background(palette.rail)
    }

    private func localBoard(_ board: ProjectBoard, hasLinkedGoal: Bool) -> some View {
        LazyVStack(alignment: .leading, spacing: 13) {
            Text(words(board.summary == .unavailable ? "Tasks" : "Whole project board")).font(.headline)
            switch board.summary {
            case .reported(let totals):
                if totals.total == 0 {
                    Text(words("No tasks yet")).foregroundStyle(.secondary)
                } else if hasLinkedGoal {
                    // A fourth goal track would imply that these counts share
                    // the linked goal's evidence and denominator.
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(words("Marked as done")).foregroundStyle(.secondary)
                        Spacer(minLength: 0)
                        fraction(totals.done, totals.total).fontWeight(.semibold)
                    }
                    .animation(reduced ? nil : .smooth(duration: 0.32), value: totals)
                } else {
                    meter("Marked as done", totals.done, totals.total, palette.copper)
                }
            case .inconsistent:
                Label(words("The server returned an unexpected response."), systemImage: "exclamationmark.triangle")
                    .foregroundStyle(palette.copper)
            case .unavailable:
                EmptyView()
            }
            ForEach(board.open, id: \.number) { task in boardRow(task) }
            if !board.recent.isEmpty {
                Text(words(board.summary == .unavailable ? "Done" : "Completed in the last 24 hours"))
                    .font(.subheadline.weight(.semibold)).fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 4)
                ForEach(board.recent, id: \.number) { task in boardRow(task) }
            }
        }
    }

    private func boardRow(_ task: TaskItem) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 9) {
            Text(verbatim: "#\(task.number)").font(.caption.monospacedDigit())
                .foregroundStyle(task.status == "done" ? palette.mint : palette.copper)
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: task.title).fixedSize(horizontal: false, vertical: true)
                Text(verbatim: [words.status(task.status), task.who].compactMap { $0 }.joined(separator: " · "))
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    @ViewBuilder private func roadmap(_ goal: NamedRoadmap, _ progress: RoadmapProgress) -> some View {
        Text(verbatim: goal.title).font(.system(size: 21, weight: .semibold)).fixedSize(horizontal: false, vertical: true)
        VStack(alignment: .leading, spacing: 12) {
            meter("Marked as done", progress.done, progress.total, palette.copper)
            meter("Verified by tests", progress.tested, progress.total, palette.mint)
            meter("Running on Windows", progress.running, progress.total, liveTint)
            if progress.missing > 0 {
                HStack {
                    Label(words("Unavailable"), systemImage: "exclamationmark.triangle")
                    Spacer()
                    Text("\(progress.missing)").monospacedDigit().contentTransition(.numericText())
                }.foregroundStyle(palette.copper).font(.callout)
            }
        }.animation(reduced ? nil : .smooth(duration: 0.35), value: progress.missing)
        Divider()
        Text(words("Milestones")).font(.headline)
        ForEach(progress.stages) { stage in
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: stage.milestone.title).fontWeight(.semibold)
                    Spacer(minLength: 0)
                    fraction(stage.milestone.done, stage.total)
                }
                if !stage.milestone.acceptance.isEmpty {
                    Text(verbatim: stage.milestone.acceptance).font(.callout).foregroundStyle(.secondary)
                }
                ForEach(stage.items) { item in stepRow(item) }
            }
            .fixedSize(horizontal: false, vertical: true)
            .animation(reduced ? nil : .smooth(duration: 0.32), value: stage)
        }
    }

    private func fraction(_ count: Int, _ total: Int) -> some View {
        Text("\(count)/\(total)").monospacedDigit().contentTransition(.numericText()).fixedSize()
    }

    @ViewBuilder private func meter(_ label: String, _ count: Int, _ total: Int, _ tint: Color) -> some View {
        if total > 0 {
            VStack(alignment: .leading, spacing: 5) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(words(label)).fontWeight(.medium).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                    fraction(count, total)
                }
                ProgressView(value: Double(count), total: Double(total))
                    .progressViewStyle(RoadmapTrack(
                        tint: tint, track: palette.line,
                        motion: reduced ? nil : .smooth(duration: 0.4)
                    ))
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(words(label)))
            .accessibilityValue(Text("\(count) / \(total)"))
            .animation(reduced ? nil : .smooth(duration: 0.4), value: count)
            .animation(reduced ? nil : .smooth(duration: 0.4), value: total)
        }
    }

    private func stepRow(_ item: RoadmapProgress.Item) -> some View {
        let task = item.step
        let complete = task.status == "done"
        let symbol = item.missing ? "exclamationmark.triangle" : complete ? "checkmark.circle.fill" : "circle"
        // A removed project has a placeholder instead of its original name.
        let source = task.teamMissing ?? (item.missing && task.team == "Saknas") ? words("Task") : task.team
        return HStack(alignment: .firstTextBaseline, spacing: 9) {
            Image(systemName: symbol).foregroundStyle(complete ? palette.mint : palette.copper)
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: item.missing ? words("Unavailable") : task.title)
                    .fixedSize(horizontal: false, vertical: true)
                Text(verbatim: "\(source) · #\(task.number)")
                    .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                if !item.missing {
                    Text(verbatim: [words.status(task.status), task.owner].compactMap { $0 }.joined(separator: " · "))
                        .foregroundStyle(.secondary).font(.caption)
                }
                if let revision = item.testedRevision {
                    Label(words("Verified by tests"), systemImage: "checkmark.seal")
                        .foregroundStyle(palette.mint).help(revision)
                } else if complete {
                    Text(words("Not verified")).font(.caption).foregroundStyle(.secondary)
                }
                if item.running {
                    Label(words("Running on Windows"), systemImage: "desktopcomputer").foregroundStyle(liveTint)
                }
            }
        }.font(.callout)
    }
}
