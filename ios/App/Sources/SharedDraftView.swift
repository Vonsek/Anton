import SwiftUI
import JarvisKit

struct SharedDraftView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let draft: SharedDraft
    @State private var message = ""
    @State private var sending = false
    @State private var problem: String?
    @State private var delivered = false

    var body: some View {
        NavigationStack {
            Form {
                Section("Till Antons huvudchatt") {
                    Text(model.pairing?.baseURL.host ?? "Ingen dator ansluten")
                    if let name = draft.name {
                        Label(name, systemImage: "paperclip")
                    }
                    if !draft.text.isEmpty {
                        Text(verbatim: draft.text)
                    }
                    TextField("Skriv ett meddelande", text: $message, axis: .vertical)
                }
                if let problem { Text(problem).foregroundStyle(.red) }
                if !delivered {
                    Button("Skicka till Anton") {
                        sending = true
                        Task {
                            defer { sending = false }
                            do {
                                try await model.sendShared(draft, message: message)
                                delivered = true
                                discard()
                            } catch {
                                problem = JarvisError.wrap(error).message
                            }
                        }
                    }
                    .disabled(model.pairing == nil)
                }
                Button(delivered ? "Ta bort skickat utkast" : "Radera utkast", role: .destructive) {
                    discard()
                }
            }
            .disabled(sending)
            .overlay { if sending { ProgressView() } }
            .navigationTitle("Delat med Anton")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { Button("Senare") { dismiss() }.disabled(sending) }
        }
        .interactiveDismissDisabled(sending)
    }

    private func discard() {
        do {
            try draft.discard()
            dismiss()
        } catch {
            problem = delivered ? "Skickat. Det lokala utkastet kunde inte raderas." : error.localizedDescription
        }
    }
}
