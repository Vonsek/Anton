import SwiftUI
import JarvisKit

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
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
                Section {
                    Toggle("Widget och liveaktivitet", isOn: Binding(
                        get: { model.publicStatus.enabled },
                        set: { enabled in
                            model.publicStatus.setEnabled(enabled)
                            if enabled { Task { await model.refresh() } }
                        }
                    ))
                    if let error = model.publicStatus.error {
                        Text(error).font(.caption).foregroundStyle(.secondary)
                    }
                } footer: {
                    Text("Visar antal arbetande agenter och ärenden som behöver dig. Uppdateras när Anton är öppet. Senaste avläsningen kan synas på låsskärmen.")
                }
                Section("Datorn") {
                    LabeledContent("Adress", value: model.pairing?.displayAddress ?? "–")
                    LabeledContent("Status") { ConnectionBadge() }
                    Button("Uppdatera nu") { Task { await model.refresh() } }
                }
                Section {
                    Button("Koppla från den här datorn", role: .destructive) { confirmUnpair = true }
                } footer: {
                    Text("Nyckeln tas bort från telefonen. Skanna QR-koden igen för att koppla på nytt.")
                }
                Section {
                    LabeledContent("Version", value: version)
                }
            }
            .scrollContentBackground(.hidden)
            .background(ChatPalette.paper)
            .navigationTitle("Inställningar")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Klar") { dismiss() }
                }
            }
            .confirmationDialog("Koppla från datorn?", isPresented: $confirmUnpair, titleVisibility: .visible) {
                Button("Koppla från", role: .destructive) {
                    model.unpair()
                    dismiss()
                }
                Button("Avbryt", role: .cancel) {}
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
