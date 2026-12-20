import SwiftUI
import JarvisKit

struct ResourceSettingsView: View {
    @ObservedObject var model: Workspace
    @Environment(\.words) private var words
    @Environment(\.colorScheme) private var scheme
    private var palette: Palette { Palette(dark: scheme == .dark) }

    var body: some View {
        if let controls = model.resourceControls {
            VStack(alignment: .leading, spacing: 14) {
                HStack {
                    Label(words("Resources"), systemImage: "cpu").font(.headline)
                    Spacer(minLength: 8)
                    status(controls.settings.availability).font(.callout.weight(.medium))
                }
                ViewThatFits(in: .horizontal) {
                    HStack {
                        mode(controls).fixedSize()
                        Spacer(minLength: 12)
                        pause(controls).fixedSize()
                    }
                    VStack(alignment: .leading, spacing: 10) {
                        mode(controls)
                        pause(controls)
                    }
                }
                .disabled(!model.canChangeResources)
                if model.awaitingResources || model.state.failures > 0 {
                    Button(words("Refresh")) { Task { await model.refresh() } }.disabled(model.working)
                }
            }
            .padding(15)
            .background(palette.rail, in: .rect(cornerRadius: 14))
            .overlay(RoundedRectangle(cornerRadius: 14).stroke(palette.line))
        }
        if let issue = model.resourceIssue {
            Label(words(issue), systemImage: "exclamationmark.circle").foregroundStyle(palette.copper)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    @ViewBuilder
    private func status(_ availability: HostResources.Availability) -> some View {
        if model.state.failures > 0 {
            Text(words("Unavailable")).foregroundStyle(.secondary)
        } else if model.awaitingResources || availability == .waiting {
            Label(words("Waiting"), systemImage: "clock").foregroundStyle(.secondary)
        } else if availability == .paused {
            Label(words("Paused"), systemImage: "pause.circle.fill").foregroundStyle(palette.copper)
        } else {
            Label(words("Ready"), systemImage: "checkmark.circle.fill").foregroundStyle(palette.mint)
        }
    }

    private func mode(_ controls: Workspace.ResourceControls) -> some View {
        let selection = Binding(get: { controls.settings.mode }, set: { choice in
            Task { await model.changeResources(.mode(choice), from: controls) }
        })
        return Picker(words("Resources"), selection: selection) {
            Text(words("Quiet")).tag(HostResources.Mode.quiet)
            Text(words("Balanced")).tag(HostResources.Mode.balanced)
            Text(words("Performance")).tag(HostResources.Mode.performance)
        }
        .labelsHidden().accessibilityLabel(words("Resources"))
    }

    private func pause(_ controls: Workspace.ResourceControls) -> some View {
        let paused = controls.settings.pausedHeavy
        return Button(words(paused ? "Resume" : "Pause heavy work")) {
            Task { await model.changeResources(.ownerPause(!paused), from: controls) }
        }
    }
}
