import SwiftUI
import JarvisKit

struct PermissionView: View {
    let permission: Permission
    @ObservedObject var model: Workspace
    @Environment(\.words) var words

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(words("Waiting for approval"), systemImage: "hand.raised").font(.headline)
            Text(verbatim: permission.tool).fontWeight(.medium)
            Text(verbatim: permission.detail).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            HStack {
                Button(words("Allow")) { decide(true) }.buttonStyle(.borderedProminent)
                Button(words("Deny")) { decide(false) }
            }.disabled(!model.online || model.working)
        }.padding(16).frame(maxWidth: .infinity, alignment: .leading)
            .background(.regularMaterial, in: .rect(cornerRadius: 16))
    }

    private func decide(_ allowed: Bool) {
        let id = permission.id
        Task { await model.perform { $0.decide(permission: id, allow: allowed) } }
    }
}

struct ProjectPanel: View {
    @ObservedObject var model: Workspace
    @Environment(\.words) var words
    @Environment(\.colorScheme) var scheme
    @Environment(\.accessibilityReduceMotion) var reduced
    private var palette: Palette { Palette(dark: scheme == .dark) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text(words("Goals")).font(.headline)
                if let info = model.state.detail {
                    if info.roadmapError {
                        Label(words("The server returned an unexpected response."), systemImage: "exclamationmark.triangle")
                    } else if let goal = info.roadmap {
                        Text(verbatim: goal.title).font(.system(size: 21, weight: .semibold)).fixedSize(horizontal: false, vertical: true)
                        progress(goal.done, goal.total)
                        Text(words("Milestones")).font(.headline)
                        ForEach(Array(goal.milestones.enumerated()), id: \.offset) { _, step in
                            VStack(alignment: .leading, spacing: 10) {
                                HStack(alignment: .firstTextBaseline) {
                                    Text(verbatim: step.title).fontWeight(.semibold)
                                    Spacer()
                                    Text("\(step.done)/\(step.tasks.count)").monospacedDigit().foregroundStyle(.secondary)
                                }
                                if !step.acceptance.isEmpty {
                                    Text(verbatim: step.acceptance).font(.callout).foregroundStyle(.secondary)
                                }
                                ForEach(Array(step.tasks.enumerated()), id: \.offset) { _, task in
                                    stepRow(task)
                                }
                            }.fixedSize(horizontal: false, vertical: true)
                        }
                    } else {
                        if let totals = info.goal { progress(totals.done, totals.total) }
                        Text(words("No milestones yet")).foregroundStyle(.secondary)
                        ForEach(info.tasks, id: \.number) { task in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(verbatim: task.title)
                                Text([words.status(task.status), task.who].compactMap { $0 }.joined(separator: " · "))
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                        }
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
                                Text(verbatim: member.activity).foregroundStyle(.secondary).font(.callout).lineLimit(4)
                            }
                            if member.status == "error" {
                                Button(words("Try again")) {
                                    Task { await model.perform { $0.retry(member: member.id) } }
                                }.disabled(!model.online || model.working)
                            }
                        }
                    }
                } else { ProgressView().controlSize(.small) }
            }
            .padding(20).frame(maxWidth: .infinity, alignment: .leading)
        }.background(palette.rail)
    }

    @ViewBuilder private func progress(_ done: Int, _ total: Int) -> some View {
        if total > 0 {
            VStack(alignment: .leading, spacing: 9) {
                HStack {
                    Text(words("Marked as done")).foregroundStyle(.secondary)
                    Spacer()
                    Text("\(done)/\(total)").monospacedDigit().contentTransition(.numericText())
                }
                ProgressView(value: Double(done), total: Double(total)).tint(palette.copper)
            }.animation(reduced ? nil : .smooth(duration: 0.4), value: done)
        }
    }

    private func stepRow(_ task: NamedRoadmap.Step) -> some View {
        HStack(alignment: .top, spacing: 9) {
            Image(systemName: task.status == "done" ? "checkmark.circle.fill" : "circle")
                .foregroundStyle(task.status == "done" ? palette.mint : palette.copper)
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: task.title).fixedSize(horizontal: false, vertical: true)
                Text([words.status(task.status), task.owner].compactMap { $0 }.joined(separator: " · "))
                    .foregroundStyle(.secondary).font(.caption)
                if let revision = task.testedRevision, !revision.isEmpty {
                    Label(words("Verified by tests"), systemImage: "checkmark.seal")
                        .foregroundStyle(palette.mint).help(revision)
                }
                if task.running == true {
                    Label(words("Running on Windows"), systemImage: "desktopcomputer").foregroundStyle(palette.copper)
                }
            }
        }.font(.callout)
    }
}
