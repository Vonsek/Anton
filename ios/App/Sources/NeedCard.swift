import SwiftUI
import JarvisKit

/// An approval (Ja/Nej) or an agent that stopped (Försök igen).
struct NeedCard: View {
    let need: Need

    var body: some View {
        switch need.kind {
        case .approve:
            if let p = need.permission {
                PermissionCard(permission: p, teamName: need.teamName)
            }
        case .fix:
            StoppedCard(need: need)
        default:
            EmptyView()
        }
    }
}

struct PermissionCard: View {
    @Environment(AppModel.self) private var model
    let permission: Permission
    let teamName: String
    @State private var busy = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("\(teamName) · \(permission.member) vill använda")
                .font(.footnote)
                .foregroundStyle(.secondary)
            Text(permission.tool)
                .font(.headline)
            if !permission.detail.isEmpty {
                Text(permission.detail)
                    .font(.callout.monospaced())
                    .foregroundStyle(.secondary)
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(.tertiarySystemFill), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .textSelection(.enabled)
            }
            HStack(spacing: 10) {
                Button(role: .destructive) {
                    decide(false)
                } label: {
                    Text("Nej").frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                .accessibilityLabel("Nej, neka \(permission.tool)")

                Button {
                    decide(true)
                } label: {
                    Text("Ja").frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .accessibilityLabel("Ja, tillåt \(permission.tool)")
            }
            .controlSize(.large)
            .disabled(busy)
        }
        .padding(.vertical, 4)
    }

    private func decide(_ allow: Bool) {
        busy = true
        Task {
            await model.decide(permission, allow: allow)
            busy = false
        }
    }
}

struct StoppedCard: View {
    @Environment(AppModel.self) private var model
    let need: Need

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("\(need.teamName) · \(need.memberName) har stannat")
                .font(.footnote)
                .foregroundStyle(.secondary)
            Text(need.detail)
                .font(.headline)
            Button {
                Task { await model.retry(member: need.member) }
            } label: {
                Text("Försök igen").frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
        }
        .padding(.vertical, 4)
    }
}
