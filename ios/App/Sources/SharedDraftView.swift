import SwiftUI
import JarvisKit

struct SharedDraftView: View {
    @Environment(AppModel.self) private var model
    @EnvironmentObject private var desk: Workspace
    @Environment(\.words) private var words
    @Environment(\.dismiss) private var dismiss
    let draft: SharedDraft
    @State private var message = ""
    @State private var sending = false
    @State private var problem: String?
    @State private var delivered = false

    var body: some View {
        NavigationStack {
            Form {
                Section(words("Main chat")) {
                    Text(verbatim: desk.host)
                    if let name = draft.name {
                        Label(name, systemImage: "paperclip")
                    }
                    if !draft.text.isEmpty {
                        Text(verbatim: draft.text)
                    }
                    TextField(words("Write a message"), text: $message, axis: .vertical)
                }
                if let problem { Text(words(problem)).foregroundStyle(.red) }
                if !delivered {
                    Button(words("Send")) {
                        sending = true
                        Task {
                            defer { sending = false }
                            do {
                                try await model.sendShared(draft, message: message)
                                delivered = true
                                discard()
                            } catch {
                                problem = error is CocoaError
                                    ? "Could not read the file. Choose a file smaller than 50 MB."
                                    : JarvisError.wrap(error).message
                            }
                        }
                    }
                    .disabled(!desk.online)
                }
                Button(words("Delete draft"), role: .destructive) {
                    discard()
                }
            }
            .disabled(sending)
            .overlay { if sending { ProgressView() } }
            .navigationTitle(words("Shared drafts"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { Button(words("Later")) { dismiss() }.disabled(sending) }
        }
        .interactiveDismissDisabled(sending)
    }

    private func discard() {
        do {
            try draft.discard()
            dismiss()
        } catch {
            problem = "Could not delete the draft on this iPhone."
        }
    }
}
