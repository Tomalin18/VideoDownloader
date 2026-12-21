// A folder (or search results) as a table: multi-select, double-click to play,
// right-click to rename, move, reveal in Finder or delete, ⌫ to delete.

import AppKit
import SwiftUI

struct VideoTable: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow
    let videos: [Video]
    let showFolder: Bool
    let empty: LocalizedStringKey
    @State private var selection = Set<Video.ID>()
    @State private var renaming: Video?
    @State private var name = ""
    @State private var moving: [Job] = []
    @State private var deleting: [Job] = []
    @State private var preparing = false
    @State private var failure: String?

    /// Row order by id, so the glow ring's layout order is an O(1) lookup instead of
    /// a linear `firstIndex` per cell.
    private var order: [Video.ID: Int] {
        Dictionary(videos.enumerated().map { ($1.id, $0) }, uniquingKeysWith: { first, _ in first })
    }

    var body: some View {
        let order = order
        return Table(videos, selection: $selection) {
            TableColumn("mac.column.name") { video in
                HStack(spacing: 12) {
                    Thumbnail(video: video)
                        .frame(width: 112)
                        .overlay(alignment: .bottom) {
                            if let fraction = video.fraction, !video.isFinished { WatchBar(fraction: fraction) }
                        }
                        .clipShape(.rect(cornerRadius: 5))
                        // Thin ring on the thumbnail only (no glow); the status column
                        // keeps the "preparing" text.
                        .preparingGlow(active: !video.isPlayable, cornerRadius: 5, id: video.id,
                                       order: order[video.id] ?? 0,
                                       lineWidth: 1.5, glow: false)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(video.title).font(.body.weight(.medium)).lineLimit(2)
                        if showFolder {
                            Text(video.folder.leaf).font(.caption).foregroundStyle(Theme.secondary)
                        }
                    }
                }
                .padding(.vertical, 4)
            }
            TableColumn("mac.column.watched") { video in WatchState(video: video) }
                .width(min: 90, ideal: 120, max: 160)
            TableColumn("mac.column.format") { video in
                Text((video.file as NSString).pathExtension.uppercased()).foregroundStyle(Theme.secondary)
            }
            .width(min: 50, ideal: 64, max: 90)
        }
        .contextMenu(forSelectionType: Video.ID.self) { ids in
            menu(for: ids)
        } primaryAction: { ids in
            if let video = videos.first(where: { ids.contains($0.id) }) { play(video) }
        }
        .onDeleteCommand { if !selection.isEmpty { deleting = jobs(selection) } }
        .overlay {
            if videos.isEmpty {
                ContentUnavailableView(empty, systemImage: "film.stack")
            }
        }
        .alert("manage.rename_title", isPresented: Binding(get: { renaming != nil }, set: { if !$0 { renaming = nil } })) {
            TextField("manage.name", text: $name)
            Button("manage.cancel", role: .cancel) {}
            Button("manage.save") {
                guard let video = renaming else { return }
                run { try await $0.edit(video.job, name: name) }
            }
        }
        .sheet(isPresented: Binding(get: { !moving.isEmpty }, set: { if !$0 { moving = [] } })) {
            FolderPicker(current: Set(moving.map(\.folder)).count == 1 ? moving.first?.folder : nil) { folder in
                let jobs = moving
                run { api in for job in jobs { try await api.edit(job, folder: folder) } }
            }
        }
        .confirmationDialog(deleteTitle, isPresented: Binding(get: { !deleting.isEmpty }, set: { if !$0 { deleting = [] } }),
                            titleVisibility: .visible) {
            Button("manage.delete", role: .destructive) {
                let jobs = deleting
                run { api in for job in jobs { try await api.change(job, "delete") } }
            }
        } message: {
            Text("manage.delete_message")
        }
        .alert("library.preparing", isPresented: $preparing) {} message: { Text("video.preparing") }
        .alert("manage.failed", isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })) {
        } message: {
            Text(failure ?? "")
        }
    }

    private var deleteTitle: Text {
        deleting.count == 1 ? Text("manage.delete_title \(deleting[0].title)") : Text("manage.delete_selected \(deleting.count)")
    }

    @ViewBuilder
    private func menu(for ids: Set<Video.ID>) -> some View {
        let chosen = videos.filter { ids.contains($0.id) }
        if let first = chosen.first {
            if chosen.count == 1 {
                Button { play(first) } label: { Label(first.resume == nil ? "video.play" : "video.resume", systemImage: "play.fill") }
                if first.isFinished {
                    Button("video.mark_unwatched") { Task { await model.markWatched(first, false) } }
                } else {
                    Button("video.mark_watched") { Task { await model.markWatched(first, true) } }
                }
                Divider()
                Button("manage.rename") {
                    name = first.job.title
                    renaming = first
                }
            }
            Button("manage.move") { moving = jobs(ids) }
            if chosen.count == 1, let file = LocalLibrary.file(for: first, origin: model.hosts.current?.origin) {
                Button("mac.reveal") { NSWorkspace.shared.activateFileViewerSelecting([file]) }
            }
            Divider()
            Button("manage.delete", role: .destructive) { deleting = jobs(ids) }
        }
    }

    /// Each selected video's download, once (a download may hold several files).
    private func jobs(_ ids: Set<Video.ID>) -> [Job] {
        var seen = Set<String>()
        return videos.filter { ids.contains($0.id) }.map(\.job).filter { seen.insert($0.id).inserted }
    }

    private func play(_ video: Video) {
        if video.isPlayable { openWindow(id: "player", value: video.id) } else { preparing = true }
    }

    private func run(_ work: @escaping (API) async throws -> Void) {
        Task {
            if let message = await model.change(work) { failure = message } else { selection.removeAll() }
        }
    }
}

/// "剩 12 分鐘", "已看完" or nothing.
struct WatchState: View {
    let video: Video

    var body: some View {
        if video.isFinished {
            Label("mac.watched", systemImage: "checkmark.circle.fill").foregroundStyle(Theme.accent)
        } else if let watched = video.watched, video.resume != nil {
            Text("mac.left \(max(1, Int((watched.duration - watched.seconds) / 60)))").foregroundStyle(Theme.secondary)
        } else if !video.isPlayable {
            Text("library.preparing").foregroundStyle(Theme.accent.opacity(0.9))
        }
    }
}

/// Files on this Mac when the library window is signed in to this Mac's own host.
enum LocalLibrary {
    static func file(for video: Video, origin: String?) -> URL? {
        guard let origin,
              let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first,
              let data = try? Data(contentsOf: support.appendingPathComponent("VideoDownloader/host.json")),
              let config = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let library = config["library"] as? String else { return nil }
        let relay = (config["relay"] as? [String: Any])?["origin"] as? String
        guard [config["public_url"] as? String, relay].contains(origin) else { return nil }
        let file = URL(fileURLWithPath: library).appendingPathComponent(video.folder).appendingPathComponent(video.file)
        return FileManager.default.fileExists(atPath: file.path) ? file : nil
    }
}
