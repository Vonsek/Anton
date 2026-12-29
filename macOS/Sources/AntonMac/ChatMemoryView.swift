import JarvisKit
import SwiftUI

struct MemoryMapButton: View {
    @ObservedObject var model: Workspace
    @Environment(\.words) private var words
    @State private var showing: Workspace.MapVisit?

    var body: some View {
        let visit = model.mapVisit
        Button {
            if model.memoryMap(for: visit) != nil { showing = visit }
        } label: {
            Image(systemName: "circle.hexagongrid")
        }
        .help(words("Memory map"))
        .accessibilityLabel(words("Memory map"))
        .disabled(model.memoryMap(for: visit) == nil)
        .onChange(of: visit) { _, _ in showing = nil }
        .sheet(item: $showing) { opened in
            ChatMemoryView(model: model, visit: opened)
        }
    }
}

private struct ChatMemoryView: View {
    @ObservedObject var model: Workspace
    let visit: Workspace.MapVisit
    @Environment(\.words) private var words
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var scheme
    @State private var selected: ChatMemoryMap.SourceID?
    @State private var query = ""
    @State private var onlyMemories = false
    @State private var rejected = false
    private var palette: Palette { Palette(dark: scheme == .dark) }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                VStack(alignment: .leading) {
                    Text(words("Memory map")).font(.headline)
                    if visit == model.mapVisit {
                        Text(verbatim: words.title(model.chat, in: model.state.snapshot))
                            .font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
                Spacer()
                Button(words("Close")) { dismiss() }
            }.padding()
            Divider()
            ScrollView {
                if let graph = model.memoryMap(for: visit) {
                    content(graph)
                } else {
                    Text(words("The map is unavailable. Anton will try again.")).padding()
                }
            }
        }
        .background(palette.surface)
        #if os(macOS)
        .frame(width: 440, height: 600)
        #endif
    }

    private func content(_ graph: ChatMemoryMap) -> some View {
        let page = graph.page(selected: selected, query: query, onlyMemories: onlyMemories)
        return VStack(spacing: 12) {
            if graph.hasMemories || !query.isEmpty || onlyMemories {
                TextField(words("Search the map"), text: $query).textFieldStyle(.roundedBorder)
                Toggle(words("Only memories"), isOn: $onlyMemories)
            }
            if rejected || (selected != nil && selected != page.selected?.id) {
                Text(words("Source message unavailable"))
                Button(words("Show latest")) { choose(nil) }
            } else if let node = page.selected {
                ring(page).onAppear { choose(node.id) }
                if page.newer != nil || page.older != nil {
                    HStack {
                        Button(words("Newer messages")) { choose(page.newer) }.disabled(page.newer == nil)
                        Spacer()
                        Button(words("Earlier messages")) { choose(page.older) }.disabled(page.older == nil)
                    }
                }
                card(node)
            } else {
                Text(words("No matches")).foregroundStyle(.secondary)
            }
        }
        .padding()
        .onChange(of: query) { _, _ in choose(page.selected?.id) }
        .onChange(of: onlyMemories) { _, _ in choose(page.selected?.id) }
    }

    private func choose(_ id: ChatMemoryMap.SourceID?) {
        selected = id
        rejected = false
    }

    // Same clockwise positions as the Windows phone map. Outer points count saved notes.
    private static let positions: [(CGPoint, CGPoint)] = [
        (.init(x: 140, y: 72), .init(x: 140, y: 24)),
        (.init(x: 200, y: 106), .init(x: 250, y: 82)),
        (.init(x: 200, y: 174), .init(x: 250, y: 198)),
        (.init(x: 140, y: 208), .init(x: 140, y: 256)),
        (.init(x: 80, y: 174), .init(x: 30, y: 198)),
        (.init(x: 80, y: 106), .init(x: 30, y: 82))
    ]

    private func ring(_ page: ChatMemoryMap.Page) -> some View {
        ZStack {
            Circle().stroke(palette.copper.opacity(0.35), lineWidth: 2).frame(width: 136, height: 136)
            Image(systemName: "text.bubble").font(.title2).foregroundStyle(.secondary).accessibilityHidden(true)
            ForEach(page.nodes.indices, id: \.self) { index in
                let node = page.nodes[index]
                let points = Self.positions[index * Self.positions.count / page.nodes.count]
                if !node.notes.isEmpty {
                    Path { path in
                        path.move(to: points.0)
                        path.addLine(to: points.1)
                    }.stroke(palette.mint, lineWidth: 2)
                    point(node, notes: true).position(points.1)
                }
                point(node, notes: false).position(points.0)
            }
        }.frame(width: 280, height: 280)
    }

    private func point(_ node: ChatMemoryMap.Node, notes: Bool) -> some View {
        let tint = notes ? palette.mint : palette.copper
        let active = selected == node.id
        let label = words("Message") + " \(node.number)"
        return Button {
            rejected = false
            selected = node.id
        } label: {
            Text(verbatim: "\(notes ? node.notes.count : node.number)")
                .font(.body.monospacedDigit().weight(.semibold))
                .lineLimit(1).minimumScaleFactor(0.6)
                .foregroundStyle(active ? palette.surface : tint)
                .frame(width: notes ? 32 : 40, height: notes ? 32 : 40)
                .background(active ? tint : palette.rail, in: Circle())
                .overlay(Circle().stroke(tint, lineWidth: 1.5))
                .frame(width: 44, height: 44)
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(notes ? label + ", " + words("Memories") + " \(node.notes.count)" : label)
        .accessibilityAddTraits(active ? .isSelected : [])
    }

    private func card(_ node: ChatMemoryMap.Node) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(words("Message") + " \(node.number)").font(.headline)
            if let line = model.mapCardLine(for: node, in: visit) {
                HStack {
                    Text(verbatim: words.sender(line, in: model.chat, state: model.state.snapshot))
                    Text(Date(timeIntervalSince1970: Double(line.at) / 1000), style: .time)
                }.font(.subheadline).foregroundStyle(.secondary)
            }
            if !node.notes.isEmpty {
                Label(words("Memories"), systemImage: "circle.fill").font(.caption).foregroundStyle(palette.mint)
                ForEach(node.notes) { note in
                    Text(verbatim: note.text).fixedSize(horizontal: false, vertical: true)
                }
            }
            Button(words("Open message")) {
                if model.openMapSource(node, from: visit) { dismiss() }
                else { rejected = true }
            }.buttonStyle(.borderedProminent).tint(palette.copper)
        }
        .padding().frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.raised, in: .rect(cornerRadius: 16))
    }
}
