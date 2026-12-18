import ActivityKit
import SwiftUI
import WidgetKit
import JarvisKit

private struct StatusEntry: TimelineEntry {
    var date: Date
    var value: PublicStatus?
}

private struct StatusProvider: TimelineProvider {
    func placeholder(in context: Context) -> StatusEntry { StatusEntry(date: .now) }

    private func latest() -> StatusEntry {
        guard let url = StatusAttributes.file, FileManager.default.fileExists(atPath: url.path) else {
            return StatusEntry(date: .now)
        }
        do {
            let value = try JSONDecoder().decode(PublicStatus.self, from: Data(contentsOf: url))
            return StatusEntry(date: .now, value: value)
        } catch {
            return StatusEntry(date: .now)
        }
    }

    func getSnapshot(in context: Context, completion: @escaping (StatusEntry) -> Void) {
        completion(latest())
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<StatusEntry>) -> Void) {
        completion(Timeline(entries: [latest()], policy: .never))
    }
}

private struct StatusCard: View {
    let value: PublicStatus?
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label("Anton", systemImage: "circle.hexagongrid").font(.headline).foregroundStyle(.orange)
            if let value {
                Text("\(value.working) arbetar").font(.title3.bold())
                Text("\(value.needs) behöver dig").font(.subheadline)
                (Text("Avläst ") + Text(value.at, style: .relative) + Text(" sedan"))
                    .font(.caption2).foregroundStyle(.secondary)
            } else {
                Text("Aktivera status i Anton för att se senaste avläsningen.").font(.caption)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .privacySensitive()
    }
}

private struct HomeStatus: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: StatusAttributes.kind, provider: StatusProvider()) { entry in
            StatusCard(value: entry.value).containerBackground(.background, for: .widget)
        }
        .configurationDisplayName("Anton")
        .description("Senaste bekräftade status från datorn.")
        .supportedFamilies([.systemSmall, .systemMedium])
    }
}

private struct LiveStatus: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: StatusAttributes.self) { context in
            StatusCard(value: context.state).padding()
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.center) { StatusCard(value: context.state) }
            } compactLeading: {
                Image(systemName: "circle.hexagongrid").foregroundStyle(.orange)
            } compactTrailing: {
                Text(context.isStale ? "–" : "\(context.state.working)").privacySensitive()
            } minimal: {
                Image(systemName: "circle.hexagongrid").foregroundStyle(.orange)
            }
        }
    }
}

@main
struct StatusWidgets: WidgetBundle {
    var body: some Widget { HomeStatus(); LiveStatus() }
}
