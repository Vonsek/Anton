import SwiftUI
import JarvisKit

/// Text field, mic and send, pinned at the bottom within thumb reach.
struct Composer: View {
    @Environment(AppModel.self) private var model
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let chat: ChatID
    @FocusState private var focused: Bool
    @ScaledMetric(relativeTo: .body) private var buttonSize: CGFloat = 44

    private var draft: Binding<String> {
        Binding(get: { model.draft(chat) }, set: { model.drafts[chat] = $0 })
    }

    private var canSend: Bool {
        !model.draft(chat).trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var recordingHere: Bool { model.isRecording && model.recordingChat == chat }

    var body: some View {
        HStack(alignment: .bottom, spacing: 8) {
            micButton
            TextField(chat == .jarvis ? "Skriv till Anton…" : "Skriv till Lead…", text: draft, axis: .vertical)
                .font(.custom("Manrope-Medium", size: 16, relativeTo: .body))
                .lineLimit(1...6)
                .focused($focused)
                .padding(.vertical, 11)
                .accessibilityLabel("Meddelande")
            Button {
                Task { await model.send(chat) }
            } label: {
                Image(systemName: "arrow.up")
                    .font(.body.weight(.semibold))
                    .frame(width: buttonSize, height: buttonSize)
                    .background(ChatPalette.action.opacity(canSend ? 1 : 0.8), in: Circle())
                    .foregroundStyle(ChatPalette.onAction)
            }
            .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: canSend)
            .disabled(!canSend)
            .accessibilityLabel("Skicka")
        }
        .padding(7)
        .background(ChatPalette.surface, in: RoundedRectangle(cornerRadius: 30, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 30, style: .continuous)
                .stroke(focused ? ChatPalette.action : ChatPalette.edge, lineWidth: focused ? 1.5 : 1)
                .allowsHitTesting(false)
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: focused)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(ChatPalette.paper)
        .sensoryFeedback(.impact(weight: .light), trigger: model.sendCount)
        .sensoryFeedback(.start, trigger: model.isRecording)
    }

    @ViewBuilder
    private var micButton: some View {
        Button {
            focused = false
            Task { await model.toggleRecording(for: chat) }
        } label: {
            ZStack {
                if model.isTranscribing {
                    ProgressView()
                } else {
                    Image(systemName: recordingHere ? "stop.fill" : "mic")
                        .font(.body.weight(.medium))
                }
            }
            .frame(width: buttonSize, height: buttonSize)
            .background(recordingHere ? Color.red : Color.clear, in: Circle())
            .foregroundStyle(recordingHere ? Color.white : Color.primary)
        }
        .disabled(model.isTranscribing || (model.isRecording && !recordingHere))
        .accessibilityLabel(recordingHere ? "Sluta spela in och skicka" : model.isTranscribing ? "Skriver ner" : "Spela in röst")
        .accessibilityHint(recordingHere ? "" : "Tryck, prata och tryck igen för att skicka")
    }
}
