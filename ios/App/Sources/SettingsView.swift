import SwiftUI
import UIKit
import JarvisKit

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @EnvironmentObject private var desk: Workspace
    @Environment(\.words) private var words
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @State private var confirmUnpair = false

    private var version: String {
        let info = Bundle.main.infoDictionary
        let v = info?["CFBundleShortVersionString"] as? String ?? "?"
        let b = info?["CFBundleVersion"] as? String ?? "?"
        return "\(v) (\(b))"
    }

    var body: some View {
        NavigationStack {
            Form {
                Section { LanguagePicker() }
                Section {
                    Toggle(words("Notifications"), isOn: Binding(
                        get: { model.attention.enabled },
                        set: { enabled in Task { await model.attention.setEnabled(enabled) } }
                    ))
                    if model.attention.denied {
                        Button(words("Allow notifications in iPhone Settings")) {
                            if let url = URL(string: UIApplication.openNotificationSettingsURLString) { openURL(url) }
                        }
                    }
                } footer: {
                    Text(words("iPhone decides when Anton can check in the background, so a notification can be late."))
                }
                Section {
                    Toggle(words("Read replies aloud"), isOn: Binding(
                        get: { model.speaker.enabled }, set: { model.speaker.setEnabled($0) }
                    ))
                }
                if !Extras.widget || !Extras.sharing {
                    Section {
                        if !Extras.widget { Text(words("The widget is not included in this installation.")) }
                        if !Extras.sharing { Text(words("Sharing from other apps is not included in this installation.")) }
                    }
                    .foregroundStyle(.secondary)
                }
                if Extras.widget {
                    Section {
                        Toggle(words("Widget and Live Activity"), isOn: Binding(
                            get: { model.publicStatus.enabled },
                            set: { enabled in
                                model.publicStatus.setEnabled(enabled)
                                if enabled { Task { await desk.refresh() } }
                            }
                        ))
                        if let error = model.publicStatus.error {
                            Text(words(error)).font(.caption).foregroundStyle(.secondary)
                        }
                    } footer: {
                        Text(words("Shows how many agents are working and how much needs you, also on the lock screen."))
                    }
                }
                if desk.resourceControls != nil || desk.resourceIssue != nil {
                    Section { ResourceSettingsView(model: desk) }
                }
                Section(words("Computer")) {
                    Label { Text(verbatim: desk.host).textSelection(.enabled) } icon: { Image(systemName: "desktopcomputer") }
                    LabeledContent(words("Status")) { ConnectionBadge() }
                    Button(words("Disconnect"), role: .destructive) { confirmUnpair = true }
                }
                Section { LabeledContent(words("Version"), value: version) }
            }
            .scrollContentBackground(.hidden)
            .background(ChatPalette.paper)
            .navigationTitle(words("Settings"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(words("Close")) { dismiss() }
                }
            }
            .confirmationDialog(words("Disconnect this iPhone?"), isPresented: $confirmUnpair, titleVisibility: .visible) {
                Button(words("Disconnect"), role: .destructive) {
                    dismiss()
                    desk.disconnect()
                }
                Button(words("Cancel"), role: .cancel) {}
            } message: {
                Text(words("This removes the saved link, drafts and recordings on this iPhone. Your messages stay on Windows."))
            }
        }
    }
}

struct ToastView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack {
            if let toast = model.toast {
                Text(toast.text)
                    .font(.subheadline)
                    .multilineTextAlignment(.leading)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 14, style: .continuous)
                            .stroke(toast.isError ? Color.red.opacity(0.5) : Color.clear, lineWidth: 1)
                    )
                    .padding(.horizontal, 16)
                    .padding(.bottom, 84)
                    .transition(reduceMotion ? .opacity : .move(edge: .bottom).combined(with: .opacity))
                    .onTapGesture { model.toast = nil }
                    .task(id: toast.id) {
                        try? await Task.sleep(for: .seconds(toast.isError ? 4 : 2.6))
                        if model.toast?.id == toast.id { model.toast = nil }
                    }
                    .accessibilityAddTraits(.isStaticText)
            }
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.2), value: model.toast)
        .allowsHitTesting(model.toast != nil)
    }
}
