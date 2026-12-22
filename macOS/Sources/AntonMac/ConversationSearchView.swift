import SwiftUI
import JarvisKit

struct ConversationSearchView: View {
    @ObservedObject var model: Workspace
    @Binding var presented: Bool
    @Binding var query: String
    @Environment(\.words) private var words
    @Environment(\.colorScheme) private var scheme
    @FocusState private var focused: Bool
    private var palette: Palette { Palette(dark: scheme == .dark) }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Image(systemName: "magnifyingglass").foregroundStyle(palette.copper)
                TextField(words("Search conversations"), text: Binding(get: { query }, set: {
                    model.closeSearch()
                    query = $0
                }))
                .textFieldStyle(.plain).font(.title3).focused($focused)
                .onSubmit { if let first = model.searchHits.first { open(first) } }
                if !query.isEmpty {
                    Button {
                        model.closeSearch()
                        query = ""
                        focused = true
                    } label: { Image(systemName: "xmark.circle.fill") }
                    .buttonStyle(.plain).foregroundStyle(.secondary)
                    .accessibilityLabel(words("Clear search"))
                }
                Button(words("Close")) { close() }.keyboardShortcut(.cancelAction)
            }
            .padding(20)
            Divider()
            if let issue = model.searchIssue {
                Label(words(issue), systemImage: "exclamationmark.circle")
                    .foregroundStyle(palette.copper).padding(18)
            } else if model.searching {
                HStack {
                    ProgressView().controlSize(.small)
                    Text(words("Searching"))
                }.padding(24)
            } else if model.searchHits.isEmpty && !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text(words("No matches")).foregroundStyle(.secondary).padding(24)
            }
            if !model.searchHits.isEmpty {
                ScrollView {
                    LazyVStack(spacing: 4) {
                        ForEach(model.searchHits) { hit in
                            Button { open(hit) } label: {
                                HStack(alignment: .top, spacing: 12) {
                                    Image(systemName: hit.chat == .jarvis || model.state.snapshot?.team(hit.hostTeam)?.isThread == true ? "bubble.left" : "folder")
                                        .foregroundStyle(palette.copper).frame(width: 20)
                                    VStack(alignment: .leading, spacing: 6) {
                                        HStack {
                                            Text(verbatim: words.title(hit.chat, in: model.state.snapshot)).font(.headline).lineLimit(1)
                                            Spacer()
                                            Text(Date(timeIntervalSince1970: Double(hit.at) / 1000), style: .date)
                                                .font(.caption).foregroundStyle(.secondary)
                                        }
                                        Text(verbatim: hit.preview).lineLimit(2).foregroundStyle(.secondary)
                                            .multilineTextAlignment(.leading)
                                    }
                                }
                                .padding(14).contentShape(Rectangle())
                                .background(palette.raised, in: .rect(cornerRadius: 12))
                            }
                            .buttonStyle(.plain)
                            .disabled(model.searching || model.working || !model.online)
                        }
                    }.padding(10)
                }
                .frame(height: min(355, CGFloat(model.searchHits.count) * 86 + 20))
            }
        }
        .frame(width: 530)
        .background(palette.surface)
        .onAppear { focused = true }
        .task(id: query) { await model.searchConversations(query) }
    }

    private func open(_ hit: ConversationMatch) {
        Task { if await model.openSearchHit(hit) { close() } }
    }

    private func close() {
        model.closeSearch()
        presented = false
    }
}
