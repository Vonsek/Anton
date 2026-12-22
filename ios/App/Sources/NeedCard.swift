import SwiftUI
import JarvisKit

/// Something that waits for the owner in any conversation, answered from the list.
struct NeedCard: View {
    @EnvironmentObject private var desk: Workspace
    @Environment(\.words) private var words
    let need: Need
    let open: (ChatID) -> Void

    private var chat: ChatID { need.team == desk.state.teamID(for: .jarvis) ? .jarvis : .team(need.team) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let request = desk.listedApproval(for: need) {
                source(member: request.permission.member)
                Text(verbatim: words.tool(request.permission.tool)).font(.headline)
                if !request.permission.detail.isEmpty {
                    Text(verbatim: Permission.visible(request.permission.detail))
                        .font(.callout.monospaced())
                        .foregroundStyle(.secondary)
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color(.tertiarySystemFill), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .textSelection(.enabled)
                }
                HStack(spacing: 10) {
                    Button(role: .destructive) {
                        Task { await desk.decideListed(request, allow: false) }
                    } label: { Text(words("Deny")).frame(maxWidth: .infinity) }
                    .buttonStyle(.bordered)
                    .accessibilityLabel(words("Deny") + ", " + words.tool(request.permission.tool))
                    if request.permission.needsOpening {
                        Button { open(chat) } label: { Text(words("Show the whole request")).frame(maxWidth: .infinity) }
                            .buttonStyle(.borderedProminent)
                            .accessibilityLabel(words("Show the whole request") + ", " + words.tool(request.permission.tool))
                    } else {
                        Button {
                            Task { await desk.decideListed(request, allow: true) }
                        } label: { Text(words("Allow")).frame(maxWidth: .infinity) }
                        .buttonStyle(.borderedProminent)
                        .accessibilityLabel(words("Allow") + ", " + words.tool(request.permission.tool))
                    }
                }
                .controlSize(.large)
                .disabled(!desk.online || desk.working)
            } else if let issue = desk.listedInterruption(for: need) {
                source(member: need.memberName)
                Text(verbatim: words.host(need.detail)).font(.headline)
                Button {
                    Task { await desk.retryListed(issue) }
                } label: { Text(words("Try again")).frame(maxWidth: .infinity) }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .disabled(!desk.online || desk.working)
            }
        }
        .padding(.vertical, 4)
    }

    private func source(member: String) -> some View {
        Button { open(chat) } label: {
            HStack(spacing: 6) {
                Text(verbatim: [words.title(chat, in: desk.state.snapshot), member].filter { !$0.isEmpty }.joined(separator: " · "))
                Image(systemName: "chevron.forward").accessibilityHidden(true)
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
            .frame(minHeight: 28)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
